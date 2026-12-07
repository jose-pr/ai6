import 'dart:async';

import 'package:material_ui/material_ui.dart';

import 'agent_connector.dart';
import 'agent_sources.dart';
import 'hand_agents.dart';
import '../theme/oo_theme.dart';

const _mono = TextStyle(fontFamily: 'monospace');

/// The origin of this page, which an agent's `pair-accept` must list with `--origin`.
String _pageOrigin() {
  try {
    return Uri.base.origin;
  } on Object {
    return 'the page\'s origin';
  }
}

/// The page's words for what a provider's connection is.
const providerLifetimeNote =
    'A connection through your browser\'s provider ends when this tab does. '
    'For work that should keep going after you close it, connect a relay above.';

/// What WebMCP means here, said once on the page when the browser offers it.
const webMcpNote =
    'This browser offers WebMCP. AI6\'s tools are not registered there: a '
    'connected agent already gets them under a token for one conversation, '
    'while a WebMCP registration would offer them to any agent this browser '
    'runs, outside that token.';

/// The agents a browser provider offers, the agents added by hand, and what the deployment
/// loosened. Everything it connects is only tried here: an agent is given AI6's tools when a
/// conversation uses it.
class AgentSourcesView extends StatelessWidget {
  const AgentSourcesView({
    required this.sources,
    required this.apiOrigin,
    super.key,
  });

  final AgentSources sources;
  final Uri apiOrigin;

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: 16,
      children: [
        if (sources.settings.weakenings.isNotEmpty)
          _WeakenedCard(lines: sources.settings.weakenings),
        if (sources.browser != null && sources.connector != null)
          _ProviderCard(
            browser: sources.browser!,
            connector: sources.connector!,
            apiOrigin: apiOrigin,
          ),
        _HandCard(sources: sources),
      ],
    );
  }
}

class _WeakenedCard extends StatelessWidget {
  const _WeakenedCard({required this.lines});

  final List<String> lines;

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    return Semantics(
      container: true,
      label: 'Settings your deployment loosened',
      child: Card(
        key: const ValueKey('agent-weakenings'),
        margin: EdgeInsets.zero,
        child: Padding(
          padding: const EdgeInsets.all(16),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            spacing: 6,
            children: [
              Row(
                spacing: 8,
                children: [
                  Icon(Icons.warning_amber, color: tokens.warning),
                  Text(
                    'Loosened by your deployment',
                    style: Theme.of(context).textTheme.titleSmall
                        ?.copyWith(color: tokens.warning),
                  ),
                ],
              ),
              for (final line in lines) Text('• $line'),
            ],
          ),
        ),
      ),
    );
  }
}

class _Chip extends StatelessWidget {
  const _Chip(this.label, this.color);

  final String label;
  final Color color;

  @override
  Widget build(BuildContext context) => Container(
    padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
    decoration: BoxDecoration(
      borderRadius: BorderRadius.circular(999),
      border: Border.all(color: color.withValues(alpha: 0.6)),
    ),
    child: Text(
      label,
      style: Theme.of(context).textTheme.labelSmall?.copyWith(color: color),
    ),
  );
}

class _ProviderCard extends StatefulWidget {
  const _ProviderCard({
    required this.browser,
    required this.connector,
    required this.apiOrigin,
  });

  final BrowserAgents browser;
  final AgentConnector connector;
  final Uri apiOrigin;

  @override
  State<_ProviderCard> createState() => _ProviderCardState();
}

class _ProviderCardState extends State<_ProviderCard> {
  List<SourceAgent> _agents = const [];
  final _results = <String, String>{};
  final _busy = <String>{};
  String? _error;
  bool _asking = false;
  StreamSubscription<void>? _changes;

  @override
  void initState() {
    super.initState();
    _changes = widget.browser.changes.listen((_) => unawaited(_load()));
    unawaited(_load());
  }

  @override
  void dispose() {
    unawaited(_changes?.cancel());
    super.dispose();
  }

  Future<void> _load() async {
    try {
      final agents = await widget.browser.agents();
      if (mounted) setState(() => _agents = agents);
    } on Object {
      // No provider answered: the card says what works without one.
    }
  }

  Future<void> _ask() async {
    setState(() {
      _asking = true;
      _error = null;
    });
    try {
      final here = originOf(Uri.base);
      final mcp = originOf(widget.apiOrigin);
      final agents = await widget.browser.request(
        purpose:
            'Moneypenny, your assistant in AI6, would answer you with your '
            'own agent, and give it AI6\'s tools for that one conversation.',
        mcpOrigins: [if (mcp != here) mcp],
        peers: [for (final agent in _agents) agent.id],
      );
      if (mounted) setState(() => _agents = agents);
    } on Object {
      // The provider's own window said no, or was closed; it never says which.
      if (mounted) {
        setState(
          () => _error = 'Your provider offered no agents to this page.',
        );
      }
    } finally {
      if (mounted) setState(() => _asking = false);
    }
  }

  Future<void> _check(SourceAgent agent) async {
    setState(() {
      _busy.add(agent.id);
      _results.remove(agent.id);
    });
    String result;
    try {
      final checked = await widget.connector.check(agent);
      result = checked.summary;
    } on AgentRefused catch (refused) {
      result = refused.reason;
    } on Object {
      result = 'The agent could not be reached.';
    }
    if (mounted) {
      setState(() {
        _busy.remove(agent.id);
        _results[agent.id] = result;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final tokens = OoTokens.of(context);
    final muted = theme.textTheme.bodySmall?.copyWith(color: tokens.muted);
    final browser = widget.browser;
    final names = [for (final one in browser.providers) one.name];
    return Card(
      key: const ValueKey('provider-card'),
      margin: EdgeInsets.zero,
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          spacing: 10,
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
                    'Agents your browser offers',
                    style: theme.textTheme.titleMedium,
                  ),
                ),
                if (browser.present)
                  FilledButton.icon(
                    key: const ValueKey('provider-ask'),
                    onPressed: _asking ? null : () => unawaited(_ask()),
                    icon: const Icon(Icons.travel_explore),
                    label: const Text('Ask for my agents'),
                  ),
              ],
            ),
            if (!browser.present)
              Text(
                'No provider has announced itself to this page. Without one, '
                'connect a relay above. If you have a provider, allow this '
                'site to ask for your agents in it; this page keeps '
                'listening.',
                key: const ValueKey('provider-none'),
                style: muted,
              )
            else ...[
              Text(
                'Provided by ${names.isEmpty ? 'your browser' : names.join(', ')}. '
                'The provider asks you in its own window; this page learns '
                'only the agents you grant.',
                style: muted,
              ),
              if (_error case final error?)
                Semantics(
                  liveRegion: true,
                  child: Text(error, style: TextStyle(color: tokens.warning)),
                ),
              if (_agents.isEmpty && _error == null)
                Text(
                  'No agent is granted to this page yet.',
                  key: const ValueKey('provider-empty'),
                  style: muted,
                ),
              for (final agent in _agents) _agentCard(context, agent),
            ],
            Text(providerLifetimeNote, style: muted),
            if (browser.webMcp)
              Text(
                webMcpNote,
                key: const ValueKey('webmcp-note'),
                style: muted,
              ),
          ],
        ),
      ),
    );
  }

  Widget _agentCard(BuildContext context, SourceAgent agent) {
    final theme = Theme.of(context);
    final tokens = OoTokens.of(context);
    final provider = [
      for (final one in widget.browser.providers)
        if (one.uuid == agent.provider) one.name,
    ];
    final refusal = unverifiedReason(agent, widget.connector.settings);
    final result = _results[agent.id];
    return Semantics(
      container: true,
      label: 'Agent ${agent.label}',
      child: Container(
        key: ValueKey('provider-agent-${agent.id}'),
        padding: const EdgeInsets.all(12),
        decoration: BoxDecoration(
          color: tokens.raised,
          borderRadius: BorderRadius.circular(8),
          border: Border.all(color: tokens.border),
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          spacing: 6,
          children: [
            Wrap(
              spacing: 8,
              runSpacing: 4,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                Text(agent.label, style: theme.textTheme.titleSmall),
                _Chip(agent.source, tokens.muted),
                if (provider.isNotEmpty) _Chip(provider.first, tokens.muted),
                _Chip(
                  agent.verified
                      ? 'Identity verified'
                      : 'Identity not verified',
                  agent.verified ? tokens.success : tokens.warning,
                ),
              ],
            ),
            if (refusal != null)
              Text(
                refusal,
                key: ValueKey('provider-refusal-${agent.id}'),
                style: TextStyle(color: tokens.warning),
              ),
            Align(
              alignment: Alignment.centerLeft,
              child: OutlinedButton(
                key: ValueKey('provider-check-${agent.id}'),
                onPressed: _busy.contains(agent.id) || refusal != null
                    ? null
                    : () => unawaited(_check(agent)),
                child: Text(
                  _busy.contains(agent.id) ? 'Connecting…' : 'Try this agent',
                ),
              ),
            ),
            if (result != null)
              Semantics(
                liveRegion: true,
                child: Text(
                  result,
                  key: ValueKey('provider-result-${agent.id}'),
                ),
              ),
          ],
        ),
      ),
    );
  }
}

class _HandCard extends StatefulWidget {
  const _HandCard({required this.sources});

  final AgentSources sources;

  @override
  State<_HandCard> createState() => _HandCardState();
}

class _HandCardState extends State<_HandCard> {
  final _label = TextEditingController();
  final _url = TextEditingController();
  final _peer = TextEditingController();
  final _pin = TextEditingController();
  List<HandAgent> _entries = const [];
  final _results = <String, String>{};
  String? _error;

  /// This browser's key, or why it could not be read; null until known.
  String? _browserKey;
  String? _keyNote;
  String? _forgotten;

  HandAgents get _hand => widget.sources.hand;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
    unawaited(_loadKey());
  }

  @override
  void dispose() {
    _label.dispose();
    _url.dispose();
    _peer.dispose();
    _pin.dispose();
    super.dispose();
  }

  Future<void> _load() async {
    final entries = await _hand.list();
    if (mounted) setState(() => _entries = entries);
  }

  Future<void> _loadKey() async {
    final key = _hand.key;
    if (key == null || !widget.sources.web) return;
    String? id;
    String? note;
    try {
      id = await key.peerId();
    } on AgentRefused catch (refused) {
      note = refused.reason;
    } on Object {
      note = 'This browser\'s key could not be read.';
    }
    if (!mounted) return;
    setState(() {
      _browserKey = id;
      _keyNote = note;
    });
  }

  Future<void> _forget() async {
    final key = _hand.key;
    if (key == null) return;
    final sure = await showDialog<bool>(
      context: context,
      builder: (dialog) => AlertDialog(
        title: const Text('Forget this browser\'s agent key?'),
        content: const Text(
          'This deletes the key this browser proves to agents. Your entries '
          'and their pinned peer IDs stay, but each agent must admit the new '
          'key: pair it again with a PIN.',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(dialog).pop(false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(dialog).pop(true),
            child: const Text('Forget'),
          ),
        ],
      ),
    );
    if (!(sure ?? false)) return;
    String result;
    try {
      await key.forget();
      result =
          'This browser\'s key was deleted. Each agent must pair again to '
          'admit the new one.';
    } on AgentRefused catch (refused) {
      result = refused.reason;
    } on Object {
      result = 'This browser\'s key could not be deleted.';
    }
    if (!mounted) return;
    setState(() => _forgotten = result);
    await _loadKey();
  }

  Future<void> _add() async {
    setState(() => _error = null);
    try {
      var entry = await _hand.add(
        label: _label.text,
        url: _url.text,
        peerId: _peer.text,
      );
      if (!entry.pinned && _pin.text.trim().isNotEmpty) {
        entry = await _hand.pair(entry, _pin.text);
      }
      _label.clear();
      _url.clear();
      _peer.clear();
      await _load();
    } on AgentRefused catch (refused) {
      setState(() => _error = refused.reason);
      await _load();
    } on Object {
      setState(() => _error = 'The agent could not be reached to pair.');
      await _load();
    } finally {
      // A PIN is for one try: a wrong one is used up at the agent.
      _pin.clear();
    }
  }

  Future<void> _pair(HandAgent entry) async {
    if (_pin.text.trim().isEmpty) {
      setState(() => _results[entry.id] = 'Type the PIN above, then pair.');
      return;
    }
    try {
      await _hand.pair(entry, _pin.text);
      setState(() => _results.remove(entry.id));
      await _load();
    } on AgentRefused catch (refused) {
      setState(() => _results[entry.id] = refused.reason);
    } on Object {
      setState(() => _results[entry.id] = 'The agent could not be reached.');
    } finally {
      _pin.clear();
    }
  }

  Future<void> _try(HandAgent entry) async {
    String result;
    try {
      final connection = await _hand.connect(entry);
      result = (await AgentConnector.inspect(connection)).summary;
    } on AgentRefused catch (refused) {
      result = refused.reason;
    } on Object {
      result = 'The agent could not be reached.';
    }
    if (mounted) setState(() => _results[entry.id] = result);
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final tokens = OoTokens.of(context);
    final muted = theme.textTheme.bodySmall?.copyWith(color: tokens.muted);
    final sources = widget.sources;
    final blocked = sources.web && sources.settings.origins.isEmpty;
    return Card(
      key: const ValueKey('hand-card'),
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
                'Agents added by hand',
                style: theme.textTheme.titleMedium,
              ),
            ),
            if (blocked)
              Text(
                'This page may not dial agents: your deployment lists no '
                'origin for it (oo.agents.origins). Use an agent your browser '
                'provides, or the desktop app.',
                key: const ValueKey('hand-blocked'),
                style: TextStyle(color: tokens.warning),
              )
            else ...[
              Text(
                'An agent\'s link address and its peer ID, or a PIN to pair '
                'with. An agent connects only after its key is pinned or '
                'paired: an address alone is never trusted.',
                style: muted,
              ),
              TextField(
                key: const ValueKey('hand-label'),
                controller: _label,
                decoration: const InputDecoration(labelText: 'Name'),
              ),
              TextField(
                key: const ValueKey('hand-url'),
                controller: _url,
                decoration: const InputDecoration(
                  labelText: 'Link address (wss://…)',
                ),
              ),
              TextField(
                key: const ValueKey('hand-peer'),
                controller: _peer,
                decoration: const InputDecoration(labelText: 'Peer ID'),
              ),
              TextField(
                key: const ValueKey('hand-pin'),
                controller: _pin,
                obscureText: true,
                decoration: const InputDecoration(
                  labelText: 'Or a PIN to pair with',
                ),
              ),
              if (sources.web) ...[
                Text(
                  'To pair, the agent\'s pair-accept must list --origin '
                  '${_pageOrigin()}.',
                  key: const ValueKey('hand-origin-hint'),
                  style: muted,
                ),
                if (_hand.key != null) ..._browserKeyLines(context, muted),
              ],
              if (_error case final error?)
                Semantics(
                  liveRegion: true,
                  child: Text(
                    error,
                    key: const ValueKey('hand-error'),
                    style: TextStyle(color: tokens.danger),
                  ),
                ),
              Align(
                alignment: Alignment.centerLeft,
                child: FilledButton(
                  key: const ValueKey('hand-add'),
                  onPressed: () => unawaited(_add()),
                  child: const Text('Add agent'),
                ),
              ),
              for (final entry in _entries) _entryCard(context, entry),
            ],
            if (!sources.web)
              Text(
                'Finding agents on your network (DNS-SD) is not in this build: '
                'add one by hand.',
                key: const ValueKey('hand-no-discovery'),
                style: muted,
              ),
          ],
        ),
      ),
    );
  }

  /// This browser's key, so an agent can be told to admit it by hand, and the way to forget it.
  List<Widget> _browserKeyLines(BuildContext context, TextStyle? muted) => [
    if (_browserKey case final id?)
      SelectableText(
        'This browser\'s key: $id',
        key: const ValueKey('hand-browser-key'),
        style: _mono,
      )
    else if (_keyNote case final note?)
      Text(
        note,
        key: const ValueKey('hand-browser-key-note'),
        style: TextStyle(color: OoTokens.of(context).warning),
      ),
    Align(
      alignment: Alignment.centerLeft,
      child: TextButton(
        key: const ValueKey('hand-forget'),
        onPressed: () => unawaited(_forget()),
        child: const Text('Forget this browser\'s agent key'),
      ),
    ),
    if (_forgotten case final said?)
      Semantics(
        liveRegion: true,
        child: Text(said, key: const ValueKey('hand-forgotten'), style: muted),
      ),
  ];

  Widget _entryCard(BuildContext context, HandAgent entry) {
    final tokens = OoTokens.of(context);
    final result = _results[entry.id];
    return Container(
      key: ValueKey('hand-entry-${entry.id}'),
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(
        color: tokens.raised,
        borderRadius: BorderRadius.circular(8),
        border: Border.all(color: tokens.border),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: 6,
        children: [
          Wrap(
            spacing: 8,
            runSpacing: 4,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: [
              Text(entry.label, style: Theme.of(context).textTheme.titleSmall),
              _Chip(
                entry.pinned ? 'Key pinned' : 'Key not pinned',
                entry.pinned ? tokens.success : tokens.warning,
              ),
            ],
          ),
          SelectableText(entry.url.toString(), style: _mono),
          if (entry.peerId case final peer?) SelectableText(peer, style: _mono),
          Wrap(
            spacing: 8,
            runSpacing: 4,
            children: [
              if (entry.pinned) ...[
                OutlinedButton(
                  key: ValueKey('hand-connect-${entry.id}'),
                  onPressed: () => unawaited(_try(entry)),
                  child: const Text('Try this agent'),
                ),
                if (_hand.key != null)
                  TextButton(
                    key: ValueKey('hand-pair-${entry.id}'),
                    onPressed: () => unawaited(_pair(entry)),
                    child: const Text('Pair again with a PIN'),
                  ),
              ] else
                OutlinedButton(
                  key: ValueKey('hand-pair-${entry.id}'),
                  onPressed: () => unawaited(_pair(entry)),
                  child: const Text('Pair with the PIN'),
                ),
              TextButton(
                key: ValueKey('hand-remove-${entry.id}'),
                onPressed: () async {
                  await _hand.remove(entry);
                  await _load();
                },
                child: const Text('Remove'),
              ),
            ],
          ),
          if (!entry.pinned)
            Text(
              'Not pinned: it cannot connect until its key is pinned or paired.',
              key: ValueKey('hand-unpinned-${entry.id}'),
              style: TextStyle(color: tokens.warning),
            ),
          if (result != null)
            Semantics(
              liveRegion: true,
              child: Text(result, key: ValueKey('hand-result-${entry.id}')),
            ),
        ],
      ),
    );
  }
}
