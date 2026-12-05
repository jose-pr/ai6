import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../shell/oo_freshness.dart';
import '../theme/oo_theme.dart';
import 'assistant_controller.dart';
import 'own_agent_page.dart' show AgentLink, OwnAgentApi;
import 'provider_chat.dart';

/// Where a proposal made in an own agent's conversation says it came from.
const proposedByOwnAgent = 'Proposed by your agent, outside AI6';

/// [proposedByOwnAgent] as the line a proposal card carries.
class ProposedByOwnAgentLine extends StatelessWidget {
  const ProposedByOwnAgentLine({super.key});

  @override
  Widget build(BuildContext context) => Text(
    proposedByOwnAgent,
    key: const ValueKey('proposal-origin'),
    style: Theme.of(context).textTheme.labelMedium
        ?.copyWith(color: OoTokens.of(context).warning),
  );
}

/// [child] under the line that says an own agent proposed it, when [show].
class ProposedByOwnAgent extends StatelessWidget {
  const ProposedByOwnAgent({
    required this.show,
    required this.child,
    super.key,
  });

  final bool show;
  final Widget child;

  @override
  Widget build(BuildContext context) => show
      ? Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          spacing: 4,
          children: [const ProposedByOwnAgentLine(), child],
        )
      : child;
}

/// What a conversation on a provider's or a hand-added agent adds to the strip: its connection is
/// the page's, so it ends with the tab.
const providerEndsWithTab =
    'This connection ends when this tab does; connect a relay for work that '
    'should keep going.';

/// What the strip of a provider's agent adds: the page enforces the permission modes only by what
/// the agent asks of it.
const providerModesNote =
    'The permission modes rely on your agent asking before it acts.';

/// The strip's text of a provider's or a hand-added agent called [label].
String providerStripText(String label) =>
    '${ownAgentStripText(label)} $providerModesNote $providerEndsWithTab';

/// The strip's text, naming the agent by its [label].
String ownAgentStripText(String label) =>
    "Running on your agent, $label. AI6's sandbox and usage limits do not "
    'apply, and what she reads leaves AI6 through it. AI6 still limits her '
    'tools to your rights and asks you to confirm every change.';

/// The links the chat offers as places to run, read from the gateway.
class OwnAgentLinks extends ChangeNotifier {
  OwnAgentLinks(this.api, {this.providers});

  final OwnAgentApi api;

  /// The agents a provider offers and the ones added by hand, offered beside the relays.
  final ProviderChats? providers;

  List<ProviderChoice> _providerChoices = const [];

  /// The provider and hand-added agents a conversation may start on.
  List<ProviderChoice> get providerChoices => _providerChoices;

  /// The label of the provider or hand-added agent [id], or null when it is not offered now.
  String? providerLabel(String? id) {
    for (final choice in _providerChoices) {
      if (choice.id == id) return choice.label;
    }
    return null;
  }

  List<AgentLink> _links = const [];
  bool _loaded = false;
  bool _reading = false;
  bool _disposed = false;

  /// Every link the gateway listed, revoked ones included.
  List<AgentLink> get all => _links;

  bool get loaded => _loaded;

  /// Whether the person may use own agents at all.
  bool get available => api.canOwnAgent;

  /// Confirmed, unrevoked links that are connected now: the places a conversation may start.
  List<AgentLink> get choices => [
    for (final link in _links)
      if (!link.pending && !link.revoked && link.connected) link,
  ];

  AgentLink? byId(String? id) {
    for (final link in _links) {
      if (link.linkId == id) return link;
    }
    return null;
  }

  /// Reads the list again; a refused or failed read leaves what was known.
  Future<void> refresh() async {
    if (_reading || !api.canOwnAgent) return;
    _reading = true;
    try {
      final links = await api.loadAgentLinks();
      if (_disposed) return;
      _links = links;
      _loaded = true;
      notifyListeners();
    } on Object {
      // The picker shows only what was read; the Your agents page reports the failure.
    }
    try {
      final found = await providers?.choices();
      if (found != null && !_disposed) {
        _providerChoices = found;
        notifyListeners();
      }
    } on Object {
      // A provider that cannot be asked offers nothing.
    } finally {
      _reading = false;
    }
  }

  @override
  void dispose() {
    _disposed = true;
    providers?.dispose();
    super.dispose();
  }
}

/// The non-dismissible warning above the composer of a conversation on the person's own
/// agent: an icon and words in the `warning` colours, and one label for a screen reader.
class OwnAgentStrip extends StatelessWidget {
  const OwnAgentStrip({required this.label, this.provider = false, super.key});

  /// The agent's label on the Your agents page.
  final String label;

  /// Whether the agent is a provider's or one added by hand, whose connection ends with this
  /// tab: the strip says so and names the relay.
  final bool provider;

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    final text = provider ? providerStripText(label) : ownAgentStripText(label);
    return Semantics(
      container: true,
      liveRegion: true,
      label: 'Warning: $text',
      child: ExcludeSemantics(
        child: Container(
          key: const ValueKey('own-agent-strip'),
          margin: const EdgeInsets.symmetric(horizontal: 12),
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
          decoration: BoxDecoration(
            color: tokens.warning.withValues(alpha: 0.14),
            border: Border.all(color: tokens.warning),
            borderRadius: BorderRadius.circular(8),
          ),
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            spacing: 8,
            children: [
              Icon(
                Icons.warning_amber_rounded,
                size: 20,
                color: tokens.warning,
              ),
              Expanded(
                child: Text(
                  text,
                  style: Theme.of(context).textTheme.bodySmall
                      ?.copyWith(color: tokens.text),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

/// What each permission mode does, one line each, as the gateway applies them.
String permissionModeMeaning(PermissionMode mode) => switch (mode) {
  PermissionMode.manual => 'Asks you before each tool request.',
  PermissionMode.plan => 'Allows reading, searching and thinking; refuses the rest, a fetch included.',
  PermissionMode.auto =>
    'Allows those, fetching and edits; asks before deleting, moving, running or '
        'anything else.',
  PermissionMode.fullAccess =>
    'Allows every tool request without asking. Her changes in AI6 still need '
        'your confirmation.',
};

String permissionModeName(PermissionMode mode) => switch (mode) {
  PermissionMode.manual => 'Manual',
  PermissionMode.plan => 'Plan',
  PermissionMode.auto => 'Auto',
  PermissionMode.fullAccess => 'Full access',
};

/// The mode chooser and the model and effort pickers of a conversation on an own agent.
class OwnAgentControls extends StatelessWidget {
  const OwnAgentControls({required this.controller, super.key});

  final AssistantController controller;

  /// The options the agent offers for the model and for effort (`thought_level`).
  static List<AgentConfigOption> pickers(AgentOptions options) => [
    for (final option in options.configOptions)
      if (option.options.isNotEmpty &&
          (option.category == 'model' ||
              option.category == 'thought_level' ||
              option.id == 'model' ||
              option.id == 'effort'))
        option,
  ];

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    final theme = Theme.of(context);
    final mode = controller.permissionMode;
    final options = controller.agentOptions;
    final shown = pickers(options);
    final haveModel = shown.any(
      (option) => option.category == 'model' || option.id == 'model',
    );
    final haveEffort = shown.any(
      (option) => option.category == 'thought_level' || option.id == 'effort',
    );
    return Padding(
      padding: const EdgeInsets.fromLTRB(12, 4, 12, 0),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        spacing: 4,
        children: [
          Semantics(
            container: true,
            label: 'Permission mode',
            child: Wrap(
              key: const ValueKey('permission-modes'),
              spacing: 6,
              runSpacing: 4,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                Text('Permissions', style: theme.textTheme.labelMedium),
                for (final choice in PermissionMode.values)
                  ChoiceChip(
                    key: ValueKey('mode-${choice.wire}'),
                    selected: choice == mode,
                    visualDensity: VisualDensity.compact,
                    avatar: choice == PermissionMode.fullAccess
                        ? Icon(
                            Icons.warning_amber_rounded,
                            size: 16,
                            color: tokens.warning,
                          )
                        : null,
                    label: Text(
                      permissionModeName(choice),
                      style: choice == PermissionMode.fullAccess
                          ? TextStyle(color: tokens.warning)
                          : null,
                    ),
                    side: choice == PermissionMode.fullAccess
                        ? BorderSide(color: tokens.warning)
                        : null,
                    onSelected: choice == mode
                        ? null
                        : (_) => controller.setPermissionMode(choice),
                  ),
              ],
            ),
          ),
          Text(
            permissionModeMeaning(mode),
            key: const ValueKey('permission-mode-meaning'),
            style: theme.textTheme.bodySmall?.copyWith(
              color: mode == PermissionMode.fullAccess
                  ? tokens.warning
                  : tokens.muted,
            ),
          ),
          if (shown.isNotEmpty ||
              options.model != null ||
              options.effort != null)
            Wrap(
              spacing: 12,
              runSpacing: 4,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                for (final option in shown)
                  _OptionPicker(option: option, controller: controller),
                if (!haveModel && options.model != null)
                  Text(
                    'Model: ${options.model}',
                    style: theme.textTheme.bodySmall,
                  ),
                if (!haveEffort && options.effort != null)
                  Text(
                    'Effort: ${options.effort}',
                    style: theme.textTheme.bodySmall,
                  ),
              ],
            ),
        ],
      ),
    );
  }
}

class _OptionPicker extends StatelessWidget {
  const _OptionPicker({required this.option, required this.controller});

  final AgentConfigOption option;
  final AssistantController controller;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final known = option.options.any((c) => c.value == option.currentValue);
    return Semantics(
      container: true,
      label: option.name,
      child: Row(
        mainAxisSize: MainAxisSize.min,
        spacing: 6,
        children: [
          Text('${option.name}:', style: theme.textTheme.labelMedium),
          DropdownButton<String>(
            key: ValueKey('option-${option.id}'),
            isDense: true,
            value: known ? option.currentValue : null,
            hint: Text(
              option.currentValue.isEmpty ? 'Default' : option.currentValue,
            ),
            items: [
              for (final choice in option.options)
                DropdownMenuItem(value: choice.value, child: Text(choice.name)),
            ],
            onChanged: (value) {
              if (value != null && value != option.currentValue) {
                controller.setConfigOption(option.id, value);
              }
            },
          ),
        ],
      ),
    );
  }
}

/// Where a conversation that has not started runs: Pool or one of the connected agents.
class RunnerChoice extends StatelessWidget {
  const RunnerChoice({
    required this.links,
    required this.controller,
    super.key,
  });

  final OwnAgentLinks links;
  final AssistantController controller;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final runner = controller.runner;
    return Padding(
      padding: const EdgeInsets.fromLTRB(12, 4, 12, 0),
      child: Semantics(
        container: true,
        label: 'Where this conversation runs',
        child: Wrap(
          key: const ValueKey('runner-choice'),
          spacing: 6,
          runSpacing: 4,
          crossAxisAlignment: WrapCrossAlignment.center,
          children: [
            Text('Run on', style: theme.textTheme.labelMedium),
            ChoiceChip(
              key: const ValueKey('runner-pool'),
              selected: !runner.isOwnAgent,
              visualDensity: VisualDensity.compact,
              label: const Text('Pool'),
              onSelected: runner.isOwnAgent
                  ? (_) => controller.startOver(
                      runner: const AssistantRunner.pool(),
                    )
                  : null,
            ),
            for (final choice in links.providerChoices)
              ChoiceChip(
                key: ValueKey('runner-provider-${choice.id}'),
                selected: runner.isProvider && runner.agentId == choice.id,
                visualDensity: VisualDensity.compact,
                avatar: Icon(
                  choice.byHand ? Icons.lan_outlined : Icons.extension_outlined,
                  size: 16,
                ),
                label: Text(choice.label),
                onSelected: runner.isProvider && runner.agentId == choice.id
                    ? null
                    : (_) => controller.startOver(
                        runner: AssistantRunner.provider(choice.id),
                      ),
              ),
            for (final link in links.choices)
              ChoiceChip(
                key: ValueKey('runner-${link.linkId}'),
                selected:
                    !runner.isProvider &&
                    runner.isOwnAgent &&
                    runner.linkId == link.linkId,
                visualDensity: VisualDensity.compact,
                avatar: const Icon(Icons.hub_outlined, size: 16),
                label: Text(link.label),
                onSelected:
                    !runner.isProvider &&
                        runner.isOwnAgent &&
                        runner.linkId == link.linkId
                    ? null
                    : (_) => controller.startOver(
                        runner: AssistantRunner.ownAgent(link.linkId),
                      ),
              ),
          ],
        ),
      ),
    );
  }
}

/// What a lost link offers: how to reconnect, the transcript, and a new conversation seeded
/// from this one. It offers no way to carry on this conversation on Pool.
class LostLinkBar extends StatelessWidget {
  const LostLinkBar({
    required this.controller,
    required this.links,
    required this.onDownload,
    this.onYourAgents,
    super.key,
  });

  final AssistantController controller;
  final OwnAgentLinks links;
  final VoidCallback onDownload;
  final VoidCallback? onYourAgents;

  void _instructions(BuildContext context) {
    final provider = controller.runner.isProvider;
    unawaited(
      showDialog<void>(
        context: context,
        builder: (context) => AlertDialog(
          title: const Text('Reconnect your agent'),
          content: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            spacing: 8,
            children: [
              Text(
                provider
                    ? 'This agent was connected through this tab, so it is gone '
                          'with it or with the agent. Check it on Your agents, '
                          'or start a new conversation from this one. For work '
                          'that should outlive the tab, connect a relay there.'
                    : 'Start the relay again on the machine where your agent runs, '
                          'with the same `ai6 theater dial` command you used to '
                          'connect it. A confirmed link reconnects without a new '
                          'code.',
              ),
              const Text(
                'This conversation waits for it; it does not move to Pool. '
                'If the link was disconnected here, connect it again from '
                'Your agents.',
              ),
            ],
          ),
          actions: [
            if (onYourAgents case final open?)
              TextButton(
                onPressed: () {
                  Navigator.pop(context);
                  open();
                },
                child: const Text('Open Your agents'),
              ),
            FilledButton(
              onPressed: () => Navigator.pop(context),
              child: const Text('Done'),
            ),
          ],
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    final from = controller.conversationId;
    final others = links.choices
        .where((link) => link.linkId != controller.runner.linkId)
        .toList();
    return Padding(
      padding: const EdgeInsets.fromLTRB(12, 4, 12, 0),
      child: Container(
        key: const ValueKey('lost-link'),
        padding: const EdgeInsets.all(10),
        decoration: BoxDecoration(
          border: Border.all(color: tokens.warning),
          borderRadius: BorderRadius.circular(8),
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          spacing: 6,
          children: [
            Semantics(
              liveRegion: true,
              child: Row(
                spacing: 8,
                children: [
                  Icon(Icons.link_off, size: 18, color: tokens.warning),
                  const Expanded(
                    child: Text(
                      'Your agent is not connected. This conversation is tied '
                      'to it and stays here until it is back.',
                    ),
                  ),
                ],
              ),
            ),
            Wrap(
              spacing: 8,
              runSpacing: 4,
              children: [
                OutlinedButton.icon(
                  onPressed: () => _instructions(context),
                  icon: const Icon(Icons.help_outline, size: 18),
                  label: const Text('Reconnect instructions'),
                ),
                OutlinedButton.icon(
                  onPressed: onDownload,
                  icon: const Icon(Icons.download_outlined, size: 18),
                  label: const Text('Download'),
                ),
                PopupMenuButton<AssistantRunner>(
                  tooltip: 'New conversation from this one',
                  enabled: from != null && controller.connected,
                  onSelected: (runner) =>
                      controller.startOver(runner: runner, from: from),
                  itemBuilder: (context) => [
                    const PopupMenuItem(
                      value: AssistantRunner.pool(),
                      child: Text('On Pool'),
                    ),
                    for (final link in others)
                      PopupMenuItem(
                        value: AssistantRunner.ownAgent(link.linkId),
                        child: Text('On ${link.label}'),
                      ),
                    for (final choice in links.providerChoices)
                      if (choice.id != controller.runner.agentId)
                        PopupMenuItem(
                          value: AssistantRunner.provider(choice.id),
                          child: Text('On ${choice.label}'),
                        ),
                  ],
                  child: IgnorePointer(
                    child: FilledButton.icon(
                      onPressed: from != null && controller.connected
                          ? () {}
                          : null,
                      icon: const Icon(Icons.add_comment_outlined, size: 18),
                      label: const Text('New conversation from this one'),
                    ),
                  ),
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }
}

/// `m:ss` for [left].
String timeLeftLabel(Duration left) {
  final seconds = left.isNegative ? 0 : left.inSeconds;
  return '${seconds ~/ 60}:${(seconds % 60).toString().padLeft(2, '0')}';
}

/// A tool request of the person's own agent in Manual mode: its title, kind and input, Allow
/// once and Refuse while it waits, and the time left before the gateway refuses it.
class PermissionRequestCard extends StatefulWidget {
  const PermissionRequestCard({
    required this.entry,
    required this.onAnswer,
    super.key,
  });

  final AssistantEntry entry;

  /// Sends the answer for the request's ID.
  final void Function(String id, {required bool allow}) onAnswer;

  @override
  State<PermissionRequestCard> createState() => _PermissionRequestCardState();
}

class _PermissionRequestCardState extends State<PermissionRequestCard> {
  Timer? _tick;
  bool _answered = false;

  Map<String, Object?> get _data => widget.entry.data ?? const {};
  String get _status => _data['status'] as String? ?? 'pending';

  /// When the gateway refuses the request: the `expires_at` it sent, never a guess of this app's.
  DateTime? get _deadline {
    final expires = (_data['expires_at'] as num?)?.toDouble();
    if (expires == null) return null;
    return DateTime.fromMillisecondsSinceEpoch((expires * 1000).round());
  }

  @override
  void initState() {
    super.initState();
    _charge();
  }

  @override
  void didUpdateWidget(PermissionRequestCard oldWidget) {
    super.didUpdateWidget(oldWidget);
    _charge();
  }

  void _charge() {
    if (_status == 'pending') {
      _tick ??= Timer.periodic(const Duration(seconds: 1), (_) {
        if (mounted) setState(() {});
      });
    } else {
      _tick?.cancel();
      _tick = null;
    }
  }

  @override
  void dispose() {
    _tick?.cancel();
    super.dispose();
  }

  String _input() {
    final input = _data['input'];
    return input is String ? input : '';
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final tokens = OoTokens.of(context);
    final data = _data;
    final id = data['id'] as String? ?? '';
    final title = (data['title'] as String?) ?? widget.entry.text;
    final kind = data['kind'] as String?;
    final status = _status;
    final input = _input();
    final left = _deadline?.difference(ooClock());
    final allow = data['allow_label'] as String? ?? 'Allow once';
    final refuse = data['refuse_label'] as String? ?? 'Refuse';
    final note = (data['note'] as String?) ?? (data['reason'] as String?);
    return Card(
      key: ValueKey('permission-$id'),
      margin: EdgeInsets.zero,
      child: Padding(
        padding: const EdgeInsets.all(12),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          spacing: 6,
          children: [
            Row(
              spacing: 8,
              children: [
                Icon(Icons.gpp_maybe_outlined, size: 20, color: tokens.warning),
                Expanded(
                  child: Text(
                    'Your agent asks to use a tool',
                    style: theme.textTheme.labelLarge,
                  ),
                ),
                if (kind != null)
                  Chip(label: Text(kind), visualDensity: VisualDensity.compact),
              ],
            ),
            Text(title, style: theme.textTheme.titleSmall),
            if (input.isNotEmpty)
              SelectableText(
                input,
                maxLines: 8,
                style: const TextStyle(fontFamily: 'monospace'),
              ),
            if (status == 'pending') ...[
              if (data['note'] case final String pendingNote)
                Text(pendingNote, style: theme.textTheme.bodySmall),
              if (left != null)
                Semantics(
                  container: true,
                  label: 'Time left to answer: ${timeLeftLabel(left)}',
                  child: ExcludeSemantics(
                    child: Text(
                      left.isNegative || left == Duration.zero
                          ? 'Time is up; it is refused when the gateway hears so.'
                          : 'Time left: ${timeLeftLabel(left)}. It is refused when this runs out.',
                      key: const ValueKey('permission-time-left'),
                      style: theme.textTheme.bodySmall,
                    ),
                  ),
                ),
              Row(
                mainAxisAlignment: MainAxisAlignment.end,
                spacing: 8,
                children: [
                  TextButton(
                    onPressed: _answered
                        ? null
                        : () {
                            setState(() => _answered = true);
                            widget.onAnswer(id, allow: false);
                          },
                    child: Text(refuse),
                  ),
                  FilledButton(
                    onPressed: _answered
                        ? null
                        : () {
                            setState(() => _answered = true);
                            widget.onAnswer(id, allow: true);
                          },
                    child: Text(allow),
                  ),
                ],
              ),
            ] else
              Text(
                '${_statusWord(status)}${note == null ? '' : ': $note'}',
                key: const ValueKey('permission-status'),
                style: theme.textTheme.bodySmall,
              ),
          ],
        ),
      ),
    );
  }
}

String _statusWord(String status) => switch (status) {
  'allowed' => 'Allowed',
  'refused' => 'Refused',
  'cancelled' => 'Cancelled',
  'expired' => 'Expired, refused',
  _ => status,
};
