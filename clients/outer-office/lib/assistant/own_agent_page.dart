import 'dart:async';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../routes/socket_uri.dart';
import '../settings/oo_config.dart' show AgentSettings, RefreshSettings;
import '../shell/oo_empty.dart';
import '../shell/oo_freshness.dart';
import '../theme/oo_icon.dart';
import '../theme/oo_theme.dart';
import 'agent_connector.dart' show AgentSources;
import 'mcp_tokens.dart';
import 'agent_sources_view.dart';

const _mono = TextStyle(fontFamily: 'monospace');

/// A linked relay for a person's own agent, as returned by
/// `GET /v1/user/assistant/agent-links`.
@immutable
class AgentLink {
  const AgentLink({
    required this.linkId,
    required this.personId,
    required this.label,
    required this.peerId,
    required this.createdAt,
    required this.pending,
    this.confirmedAt,
    this.lastSeen,
    this.revokedAt,
    this.connected = false,
    this.tools = false,
  });

  final String linkId;
  final String personId;
  final String label;
  final String peerId;
  final double createdAt;
  final bool pending;
  final double? confirmedAt;
  final double? lastSeen;
  final double? revokedAt;
  final bool connected;
  final bool tools;

  bool get revoked => revokedAt != null;

  factory AgentLink.fromJson(Map<String, dynamic> json) => AgentLink(
    linkId: json['link_id'] as String,
    personId: json['person_id'] as String? ?? '',
    label: json['label'] as String,
    peerId: json['peer_id'] as String,
    createdAt: (json['created_at'] as num).toDouble(),
    pending: json['pending'] as bool? ?? (json['confirmed_at'] == null),
    confirmedAt: (json['confirmed_at'] as num?)?.toDouble(),
    lastSeen: (json['last_seen'] as num?)?.toDouble(),
    revokedAt: (json['revoked_at'] as num?)?.toDouble(),
    connected: json['connected'] as bool? ?? false,
    tools: json['tools'] as bool? ?? false,
  );
}

/// A one-time code returned by `POST /v1/user/assistant/agent-links`.
@immutable
class AgentLinkCode {
  const AgentLinkCode({
    required this.code,
    required this.expiresAt,
    required this.gatewayPeerId,
  });

  final String code;
  final double expiresAt;
  final String gatewayPeerId;

  factory AgentLinkCode.fromJson(Map<String, dynamic> json) => AgentLinkCode(
    code: json['code'] as String,
    expiresAt: (json['expires_at'] as num).toDouble(),
    gatewayPeerId: json['gateway_peer_id'] as String,
  );
}

/// What the **Your agents** page asks of Universal Exports.
abstract interface class OwnAgentApi {
  Uri get apiOrigin;
  bool get canOwnAgent;
  bool get visible;

  Future<List<AgentLink>> loadAgentLinks();
  Future<AgentLinkCode> createAgentLinkCode();
  Future<AgentLink> confirmAgentLink(String linkId);
  Future<void> revokeAgentLink(String linkId);
}

/// WebSocket URL the relay dials for [apiOrigin].
String ownAgentSocketUrl(Uri apiOrigin) =>
    socketUri(apiOrigin, '/v1/assistant/agent-link').toString();

/// The command shown on screen, reading the code from standard input (`--code -`).
String ownAgentDialCommand(Uri apiOrigin, String gatewayPeerId) =>
    'ai6 theater dial --url ${ownAgentSocketUrl(apiOrigin)} '
    '--peer $gatewayPeerId --code - -- COMMAND';

/// The command copied to the clipboard, piping [code] on standard input so it
/// never sits on the command line.
String ownAgentPipedCommand(Uri apiOrigin, String gatewayPeerId, String code) =>
    "printf '%s' '$code' | ${ownAgentDialCommand(apiOrigin, gatewayPeerId)}";

/// The `--code-file` command for starting without a shell pipe.
String ownAgentCodeFileCommand(Uri apiOrigin, String gatewayPeerId) =>
    'ai6 theater dial --url ${ownAgentSocketUrl(apiOrigin)} '
    '--peer $gatewayPeerId --code-file code.txt -- COMMAND';

/// Examples from `docs/acp.md` of ACP adapters a person can run behind `ai6 theater dial`.
const acpAdapterExamples = [
  (
    name: 'Claude (Node 22 or later)',
    command: 'npx -y @agentclientprotocol/claude-agent-acp@0.99.1',
    note: 'Set CLAUDE_CODE_EXECUTABLE to the claude binary it drives.',
  ),
  (
    name: 'Codex (Node 22 or later)',
    command: 'npx -y @agentclientprotocol/codex-acp@2.5.0',
    note: null,
  ),
  (name: 'Gemini', command: 'gemini --acp', note: null),
  (name: 'Grok', command: 'grok agent stdio', note: null),
];

/// Connects, lists, confirms and disconnects relays for a person's own agents.
class OwnAgentPage extends StatefulWidget {
  const OwnAgentPage({
    required this.api,
    this.refreshEvery = RefreshSettings.defaultSlow,
    this.sources,
    this.agentSettings,
    this.person,
    super.key,
  });

  final OwnAgentApi api;

  /// The agents a browser provider offers and the ones added by hand; null shows only relays.
  final AgentSources? sources;

  /// `[oo.agents]`: with it, and an [api] that mints tokens, the page makes its own sources.
  final AgentSettings? agentSettings;

  /// The signed-in person's ID, whose sessions and hand-added agents the page keeps.
  final String? person;

  /// How often the links list is polled while visible; null disables polling.
  final Duration? refreshEvery;

  @override
  State<OwnAgentPage> createState() => _OwnAgentPageState();
}

class _OwnAgentPageState extends State<OwnAgentPage> {
  List<AgentLink>? _links;
  String? _loadError;
  bool _forbidden = false;
  AgentLinkCode? _code;
  String? _createError;
  bool _creating = false;
  bool _acting = false;
  Timer? _pollTimer;
  Timer? _countdownTimer;
  AgentSources? _sources;
  bool _ownsSources = false;

  @override
  void initState() {
    super.initState();
    _sources = widget.sources;
    final api = widget.api;
    if (_sources == null &&
        api is McpTokenApi &&
        widget.agentSettings != null) {
      _sources = AgentSources.platform(
        tokens: api as McpTokenApi,
        settings: widget.agentSettings!,
        person: widget.person,
      );
      _ownsSources = true;
    }
    unawaited(_load());
    if (widget.refreshEvery case final every?) {
      _pollTimer = Timer.periodic(every, (_) {
        if (widget.api.visible && !_forbidden) unawaited(_load());
      });
    }
  }

  @override
  void dispose() {
    if (_ownsSources) _sources?.dispose();
    _pollTimer?.cancel();
    _countdownTimer?.cancel();
    super.dispose();
  }

  Future<void> _load() async {
    try {
      final links = await widget.api.loadAgentLinks();
      if (!mounted) return;
      setState(() {
        _links = links;
        _loadError = null;
        _forbidden = false;
      });
    } on Object catch (error) {
      if (!mounted) return;
      final forbidden =
          error.toString().contains('403') || _statusCodeOf(error) == 403;
      setState(() {
        if (forbidden) {
          _forbidden = true;
        } else {
          _loadError = _errorText(error, 'Agent links could not be read.');
        }
      });
    }
  }

  int? _statusCodeOf(Object error) {
    try {
      return (error as dynamic).statusCode as int?;
    } on Object {
      return null;
    }
  }

  String _errorText(Object error, String fallback) {
    try {
      final message = (error as dynamic).message;
      if (message is String && message.isNotEmpty) return message;
    } on Object {
      // Not a GatewayRefused.
    }
    return error is StateError ? error.message : fallback;
  }

  Future<void> _createCode() async {
    setState(() {
      _creating = true;
      _createError = null;
    });
    try {
      final created = await widget.api.createAgentLinkCode();
      if (!mounted) return;
      _countdownTimer?.cancel();
      _countdownTimer = Timer.periodic(const Duration(seconds: 1), (_) {
        if (!mounted) return;
        setState(() {
          if (_remainingSeconds() <= 0) {
            _countdownTimer?.cancel();
            _countdownTimer = null;
          }
        });
      });
      setState(() {
        _code = created;
        _creating = false;
      });
    } on Object catch (error) {
      if (!mounted) return;
      setState(() {
        _creating = false;
        _createError = _errorText(error, 'A code could not be created.');
      });
    }
  }

  int _remainingSeconds() {
    final code = _code;
    if (code == null) return 0;
    final now = ooClock().millisecondsSinceEpoch / 1000;
    return (code.expiresAt - now).ceil();
  }

  String _expiryText() {
    final left = _remainingSeconds();
    if (left <= 0) return 'Expired — generate a new code';
    if (left >= 60) {
      return 'Expires in ${left ~/ 60} min ${left % 60} s';
    }
    return 'Expires in $left s';
  }

  Future<void> _copy(String text, String confirmation) async {
    await Clipboard.setData(ClipboardData(text: text));
    if (!mounted) return;
    ScaffoldMessenger.of(context)
        .showSnackBar(SnackBar(content: Text(confirmation)));
  }

  Future<void> _confirmLink(AgentLink link) async {
    final sure = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text('Confirm ${link.label}?'),
        content: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          spacing: 10,
          children: [
            const Text(
              'Compare this peer ID with the ID your relay printed before '
              'confirming. A confirmed link may be given Moneypenny tools.',
            ),
            SelectableText(link.peerId, style: _mono),
          ],
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(context).pop(false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(context).pop(true),
            child: const Text('Confirm'),
          ),
        ],
      ),
    );
    if (sure != true || !mounted) return;
    setState(() => _acting = true);
    try {
      await widget.api.confirmAgentLink(link.linkId);
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('Confirmed ${link.label}.')));
      await _load();
    } on Object catch (error) {
      if (!mounted) return;
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(
          content: Text(_errorText(error, 'The link could not be confirmed.')),
        ),
      );
    } finally {
      if (mounted) setState(() => _acting = false);
    }
  }

  Future<void> _disconnectLink(AgentLink link) async {
    final tokens = OoTokens.of(context);
    final sure = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text('Disconnect ${link.label}?'),
        content: const Text(
          'This revokes the link, closes any live connection, and withdraws '
          'its tool tokens at once. To connect again, you will need a new '
          'one-time code.',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(context).pop(false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            style: ooDangerButton(tokens),
            onPressed: () => Navigator.of(context).pop(true),
            child: const Text('Disconnect'),
          ),
        ],
      ),
    );
    if (sure != true || !mounted) return;
    setState(() => _acting = true);
    try {
      await widget.api.revokeAgentLink(link.linkId);
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('Disconnected ${link.label}.')));
      await _load();
    } on Object catch (error) {
      if (!mounted) return;
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(
          content: Text(
            _errorText(error, 'The link could not be disconnected.'),
          ),
        ),
      );
    } finally {
      if (mounted) setState(() => _acting = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    if (_forbidden) return const SizedBox.shrink();
    final width = MediaQuery.sizeOf(context).width;
    final padding = EdgeInsets.symmetric(
      horizontal: width < 600 ? 16 : 24,
      vertical: 16,
    );
    return ListView(
      padding: padding,
      children: [
        Center(
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 920),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              spacing: 16,
              children: [
                const _PlainWordsCard(),
                if (widget.api.canOwnAgent) _buildConnectCard(context),
                _buildLinksSection(context),
                if (_sources case final sources? when widget.api.canOwnAgent)
                  AgentSourcesView(
                    sources: sources,
                    apiOrigin: widget.api.apiOrigin,
                  ),
              ],
            ),
          ),
        ),
      ],
    );
  }

  Widget _buildConnectCard(BuildContext context) {
    final tokens = OoTokens.of(context);
    final theme = Theme.of(context);
    final muted = theme.textTheme.bodySmall?.copyWith(color: tokens.muted);
    final code = _code;
    final remaining = _remainingSeconds();
    final dialCommand = code == null
        ? null
        : ownAgentDialCommand(widget.api.apiOrigin, code.gatewayPeerId);
    final pipedCommand = code == null
        ? null
        : ownAgentPipedCommand(
            widget.api.apiOrigin,
            code.gatewayPeerId,
            code.code,
          );
    final fileCommand = code == null
        ? null
        : ownAgentCodeFileCommand(widget.api.apiOrigin, code.gatewayPeerId);
    return Card(
      margin: EdgeInsets.zero,
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          spacing: 12,
          children: [
            Wrap(
              spacing: 12,
              runSpacing: 8,
              alignment: WrapAlignment.spaceBetween,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                Semantics(
                  header: true,
                  child: Text(
                    'Connect an agent',
                    style: theme.textTheme.titleMedium,
                  ),
                ),
                FilledButton.icon(
                  key: const ValueKey('own-agent-connect'),
                  onPressed: _creating ? null : () => unawaited(_createCode()),
                  icon: const Icon(Icons.link),
                  label: Text(
                    code == null ? 'Connect an agent' : 'Generate new code',
                  ),
                ),
              ],
            ),
            Text(
              'The code is a one-time secret: it binds your relay key once '
              'and is never shown again. Pass it on standard input or in a '
              'file, never on the command line.',
              style: muted,
            ),
            if (_createError case final error?)
              Semantics(
                liveRegion: true,
                child: Text(error, style: TextStyle(color: tokens.danger)),
              ),
            if (code != null &&
                dialCommand != null &&
                pipedCommand != null &&
                fileCommand != null) ...[
              Container(
                padding: const EdgeInsets.all(12),
                decoration: BoxDecoration(
                  color: tokens.raised,
                  borderRadius: BorderRadius.circular(8),
                  border: Border.all(color: tokens.border),
                ),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  spacing: 8,
                  children: [
                    Wrap(
                      spacing: 12,
                      runSpacing: 4,
                      alignment: WrapAlignment.spaceBetween,
                      crossAxisAlignment: WrapCrossAlignment.center,
                      children: [
                        Text(
                          'One-time secret code',
                          style: theme.textTheme.labelMedium,
                        ),
                        Semantics(
                          label: 'One-time code expiry',
                          child: Text(
                            _expiryText(),
                            key: const ValueKey('own-agent-code-expiry'),
                            style: theme.textTheme.labelMedium?.copyWith(
                              color: remaining <= 0
                                  ? tokens.danger
                                  : tokens.warning,
                            ),
                          ),
                        ),
                      ],
                    ),
                    Row(
                      crossAxisAlignment: CrossAxisAlignment.center,
                      spacing: 8,
                      children: [
                        Expanded(
                          child: SelectableText(
                            code.code,
                            key: const ValueKey('own-agent-code'),
                            style: _mono,
                          ),
                        ),
                        Semantics(
                          container: true,
                          button: true,
                          label: 'Copy one-time code',
                          excludeSemantics: true,
                          child: IconButton(
                            key: const ValueKey('own-agent-copy-code'),
                            tooltip: 'Copy one-time code',
                            onPressed: () => unawaited(
                              _copy(code.code, 'Copied one-time code.'),
                            ),
                            icon: const Icon(Icons.copy),
                          ),
                        ),
                      ],
                    ),
                    const Divider(height: 8),
                    Wrap(
                      spacing: 8,
                      runSpacing: 8,
                      alignment: WrapAlignment.spaceBetween,
                      crossAxisAlignment: WrapCrossAlignment.center,
                      children: [
                        Text(
                          'Relay command (reads code from standard input)',
                          style: theme.textTheme.labelMedium,
                        ),
                        Semantics(
                          container: true,
                          button: true,
                          label: 'Copy relay command',
                          excludeSemantics: true,
                          child: OutlinedButton.icon(
                            key: const ValueKey('own-agent-copy-command'),
                            onPressed: () => unawaited(
                              _copy(
                                pipedCommand,
                                'Copied relay command with code piped to stdin.',
                              ),
                            ),
                            icon: const Icon(Icons.copy, size: 16),
                            label: const Text('Copy command'),
                          ),
                        ),
                      ],
                    ),
                    SelectableText(
                      dialCommand,
                      key: const ValueKey('own-agent-command'),
                      style: _mono,
                    ),
                    const Divider(height: 8),
                    Wrap(
                      spacing: 8,
                      runSpacing: 8,
                      alignment: WrapAlignment.spaceBetween,
                      crossAxisAlignment: WrapCrossAlignment.center,
                      children: [
                        Text(
                          'From a file (without a shell pipe)',
                          style: theme.textTheme.labelMedium,
                        ),
                        Semantics(
                          container: true,
                          button: true,
                          label: 'Copy code-file command',
                          excludeSemantics: true,
                          child: OutlinedButton.icon(
                            key: const ValueKey('own-agent-copy-file-command'),
                            onPressed: () => unawaited(
                              _copy(
                                fileCommand,
                                'Copied --code-file relay command.',
                              ),
                            ),
                            icon: const Icon(Icons.copy, size: 16),
                            label: const Text('Copy --code-file command'),
                          ),
                        ),
                      ],
                    ),
                    SelectableText(
                      fileCommand,
                      key: const ValueKey('own-agent-file-command'),
                      style: _mono,
                    ),
                    Text(
                      'The relay prints its peer ID (this agent\'s peer ID: '
                      'sha256:…). Compare it with the new pending link below '
                      'before confirming.',
                      style: muted,
                    ),
                  ],
                ),
              ),
            ],
            const Divider(height: 8),
            Semantics(
              header: true,
              child: Text(
                'ACP adapter examples',
                style: theme.textTheme.labelLarge,
              ),
            ),
            for (final example in acpAdapterExamples)
              Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                spacing: 2,
                children: [
                  Text(example.name, style: theme.textTheme.labelMedium),
                  SelectableText(example.command, style: _mono),
                  if (example.note case final note?) Text(note, style: muted),
                ],
              ),
          ],
        ),
      ),
    );
  }

  Widget _buildLinksSection(BuildContext context) {
    final theme = Theme.of(context);
    final tokens = OoTokens.of(context);
    final links = _links;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: 12,
      children: [
        Row(
          children: [
            Expanded(
              child: Semantics(
                header: true,
                child: Text('Your agents', style: theme.textTheme.titleMedium),
              ),
            ),
            Semantics(
              container: true,
              button: true,
              label: 'Refresh links',
              excludeSemantics: true,
              child: IconButton(
                tooltip: 'Refresh links',
                onPressed: () => unawaited(_load()),
                icon: const Icon(Icons.refresh),
              ),
            ),
          ],
        ),
        if (_loadError != null && links != null)
          Semantics(
            liveRegion: true,
            child: Text(_loadError!, style: TextStyle(color: tokens.warning)),
          ),
        if (links == null && _loadError != null)
          OoEmptyState(
            icon: OoIconName.agents,
            title: 'Agent links could not be read.',
            body: _loadError!,
            action: ('Try again', () => unawaited(_load())),
          )
        else if (links == null)
          const Center(
            child: Padding(
              padding: EdgeInsets.all(24),
              child: CircularProgressIndicator(),
            ),
          )
        else if (links.isEmpty)
          OoEmptyState(
            icon: OoIconName.agents,
            title: 'No agents linked yet.',
            body: widget.api.canOwnAgent
                ? 'Use Connect an agent above to create a one-time code for '
                      'your relay.'
                : 'No agent links are recorded for your account.',
          )
        else
          for (final link in links)
            _AgentLinkCard(
              link: link,
              canConfirm: widget.api.canOwnAgent,
              busy: _acting,
              onConfirm: () => unawaited(_confirmLink(link)),
              onDisconnect: () => unawaited(_disconnectLink(link)),
            ),
      ],
    );
  }
}

class _PlainWordsCard extends StatelessWidget {
  const _PlainWordsCard();

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final tokens = OoTokens.of(context);
    final muted = theme.textTheme.bodySmall?.copyWith(color: tokens.muted);
    return Semantics(
      container: true,
      child: Card(
        margin: EdgeInsets.zero,
        child: Padding(
          padding: const EdgeInsets.all(16),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            spacing: 10,
            children: [
              Semantics(
                header: true,
                child: Text(
                  'What AI6 enforces on your own agent',
                  style: theme.textTheme.titleMedium,
                ),
              ),
              Text(
                'Where her reads go: anything Moneypenny reads from AI6 '
                'leaves AI6 through your agent and its model provider.',
                style: theme.textTheme.bodyMedium,
              ),
              Text(
                'What AI6 still enforces',
                style: theme.textTheme.labelLarge?.copyWith(
                  color: tokens.success,
                ),
              ),
              Text(
                '• Tools are limited to your own rights and compartments.\n'
                '• Every change in AI6 stays a proposal that you confirm here.\n'
                '• Every MCP call and confirmation is audited, and '
                'disconnecting or signing out stops her tools at once.',
                style: muted,
              ),
              Text(
                'What AI6 cannot enforce',
                style: theme.textTheme.labelLarge?.copyWith(
                  color: tokens.warning,
                ),
              ),
              Text(
                '• Your agent keeps its own network, files, tools, and audit.\n'
                '• AI6\'s sandbox, denied networks, and usage or budget limits '
                'do not apply.',
                style: muted,
              ),
            ],
          ),
        ),
      ),
    );
  }
}

class _AgentLinkCard extends StatelessWidget {
  const _AgentLinkCard({
    required this.link,
    required this.canConfirm,
    required this.busy,
    required this.onConfirm,
    required this.onDisconnect,
  });

  final AgentLink link;
  final bool canConfirm;
  final bool busy;
  final VoidCallback onConfirm;
  final VoidCallback onDisconnect;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final tokens = OoTokens.of(context);
    final muted = theme.textTheme.bodySmall?.copyWith(color: tokens.muted);
    final (String stateLabel, Color stateColor) = link.revoked
        ? ('Revoked', tokens.muted)
        : link.pending
        ? ('Pending', tokens.warning)
        : link.connected
        ? ('Connected', tokens.success)
        : ('Waiting', tokens.muted);
    return Semantics(
      container: true,
      label: 'Agent link ${link.label}, $stateLabel',
      child: Card(
        key: ValueKey('agent-link-${link.linkId}'),
        margin: EdgeInsets.zero,
        child: Padding(
          padding: const EdgeInsets.all(16),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            spacing: 8,
            children: [
              Wrap(
                spacing: 8,
                runSpacing: 6,
                alignment: WrapAlignment.spaceBetween,
                crossAxisAlignment: WrapCrossAlignment.center,
                children: [
                  Text(link.label, style: theme.textTheme.titleMedium),
                  Wrap(
                    spacing: 6,
                    runSpacing: 4,
                    children: [
                      _StateChip(label: stateLabel, color: stateColor),
                      if (!link.revoked && link.pending)
                        _StateChip(
                          label: link.connected ? 'Connected' : 'Waiting',
                          color: link.connected ? tokens.success : tokens.muted,
                        ),
                    ],
                  ),
                ],
              ),
              Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                spacing: 2,
                children: [
                  Text('Peer ID', style: muted),
                  SelectableText(link.peerId, style: _mono),
                ],
              ),
              Wrap(
                spacing: 16,
                runSpacing: 4,
                children: [
                  if (link.revoked) ...[
                    OoTime(link.revokedAt, prefix: 'Revoked '),
                    if (link.lastSeen != null)
                      OoTime(link.lastSeen, prefix: 'Last seen '),
                  ] else if (link.connected) ...[
                    OoTime(
                      link.lastSeen ?? link.createdAt,
                      prefix: 'Connected since ',
                    ),
                    if (link.pending)
                      Text(
                        'No tools until confirmed',
                        style: theme.textTheme.bodySmall?.copyWith(
                          color: tokens.warning,
                        ),
                      )
                    else if (!link.tools)
                      Text(
                        'Reconnect relay to allow tools',
                        style: theme.textTheme.bodySmall?.copyWith(
                          color: tokens.warning,
                        ),
                      ),
                  ] else ...[
                    OoTime(link.lastSeen, prefix: 'Last seen '),
                    if (link.pending)
                      Text(
                        'No tools until confirmed',
                        style: theme.textTheme.bodySmall?.copyWith(
                          color: tokens.warning,
                        ),
                      ),
                  ],
                ],
              ),
              if (!link.revoked)
                Wrap(
                  spacing: 8,
                  runSpacing: 8,
                  children: [
                    if (link.pending && canConfirm)
                      Semantics(
                        container: true,
                        button: true,
                        label: 'Confirm ${link.label}',
                        excludeSemantics: true,
                        child: FilledButton(
                          key: ValueKey('confirm-link-${link.linkId}'),
                          onPressed: busy ? null : onConfirm,
                          child: const Text('Confirm'),
                        ),
                      ),
                    Semantics(
                      container: true,
                      button: true,
                      label: 'Disconnect ${link.label}',
                      excludeSemantics: true,
                      child: OutlinedButton(
                        key: ValueKey('disconnect-link-${link.linkId}'),
                        style: OutlinedButton.styleFrom(
                          foregroundColor: tokens.danger,
                        ),
                        onPressed: busy ? null : onDisconnect,
                        child: const Text('Disconnect'),
                      ),
                    ),
                  ],
                ),
            ],
          ),
        ),
      ),
    );
  }
}

class _StateChip extends StatelessWidget {
  const _StateChip({required this.label, required this.color});

  final String label;
  final Color color;

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
      decoration: BoxDecoration(
        color: Color.alphaBlend(color.withValues(alpha: 0.14), tokens.raised),
        borderRadius: BorderRadius.circular(999),
        border: Border.all(color: color.withValues(alpha: 0.5)),
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        spacing: 6,
        children: [
          DecoratedBox(
            decoration: BoxDecoration(color: color, shape: BoxShape.circle),
            child: const SizedBox.square(dimension: 8),
          ),
          Text(
            label,
            style: Theme.of(context).textTheme.labelMedium
                ?.copyWith(color: color, fontWeight: FontWeight.w600),
          ),
        ],
      ),
    );
  }
}
