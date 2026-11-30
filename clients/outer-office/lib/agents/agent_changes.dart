import 'package:material_ui/material_ui.dart';

import '../main.dart';
import '../settings/oo_config.dart';
import '../shell/operation_names.dart';
import 'agents_page.dart';

/// Runs [change] and says [done] in a snack bar; a refusal is shown in the gateway's words.
/// Answers whether the change was made.
Future<bool> runAgentChange(
  BuildContext context,
  Future<void> Function() change,
  String done,
) async {
  final messenger = ScaffoldMessenger.of(context);
  try {
    await change();
    messenger.showSnackBar(SnackBar(content: Text(done)));
    return true;
  } on StateError catch (error) {
    messenger.showSnackBar(SnackBar(content: Text(error.message)));
    return false;
  }
}

/// Asks to what clearance and why, then lowers [agent]'s clearance in [operation].
Future<bool> lowerAgentClearance(
  BuildContext context,
  MissionBoard board,
  String operation,
  AgentSummary agent,
) async {
  final lowered = await showDialog<(String, String)>(
    context: context,
    builder: (_) => LowerClearanceDialog(
      agent: agent,
      reasonChars: board.limits.inputs.reasonChars,
    ),
  );
  if (lowered == null || !context.mounted) return false;
  return runAgentChange(
    context,
    () => board.lowerClearance(operation, agent.agent, lowered.$1, lowered.$2),
    '${agent.agent} now works at ${lowered.$1} in ${OperationNames.of(operation)}.',
  );
}

/// Asks, then removes the grant that moved [agent]'s clearance in [operation].
Future<bool> restoreAgentClearance(
  BuildContext context,
  MissionBoard board,
  String operation,
  AgentSummary agent,
) async {
  final confirmed = await showDialog<bool>(
    context: context,
    builder: (context) => AlertDialog(
      title: Text('Restore ${agent.agent}\'s configured clearance?'),
      content: Text(
        'Removes the grant in ${OperationNames.of(operation)}; ${agent.agent} works at '
        '${agent.configuredClearance ?? 'its configured clearance'} again. '
        'A raise it had earned must be signed again.',
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.of(context).pop(false),
          child: const Text('Cancel'),
        ),
        FilledButton(
          onPressed: () => Navigator.of(context).pop(true),
          child: const Text('Restore'),
        ),
      ],
    ),
  );
  if (confirmed != true || !context.mounted) return false;
  return runAgentChange(
    context,
    () => board.revokeClearanceGrant(operation, agent.agent),
    '${agent.agent} is back at its configured clearance.',
  );
}

/// Lifts [hold] from [agent], or from the route it names.
Future<bool> liftAgentHold(
  BuildContext context,
  MissionBoard board,
  String operation,
  AgentSummary agent,
  HoldSummary hold,
) => runAgentChange(
  context,
  () => board.liftHold(operation, agent.agent, hold),
  hold.wholeAgent
      ? '${agent.agent} takes new work again.'
      : 'The route of ${agent.agent} takes new work again.',
);

class LowerClearanceDialog extends StatefulWidget {
  const LowerClearanceDialog({
    required this.agent,
    required this.reasonChars,
    super.key,
  });

  final AgentSummary agent;

  /// The most characters the reason may hold; `0` for no bound.
  final int reasonChars;

  @override
  State<LowerClearanceDialog> createState() => _LowerClearanceDialogState();
}

class _LowerClearanceDialogState extends State<LowerClearanceDialog> {
  late String _clearance = widget.agent.lowerClearances.first;
  final _reason = TextEditingController();

  @override
  void dispose() {
    _reason.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AlertDialog(
    title: Text('Lower ${widget.agent.agent}\'s clearance'),
    content: Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        DropdownButton<String>(
          value: _clearance,
          items: [
            for (final clearance in widget.agent.lowerClearances)
              DropdownMenuItem(value: clearance, child: Text(clearance)),
          ],
          onChanged: (clearance) {
            if (clearance != null) setState(() => _clearance = clearance);
          },
        ),
        TextField(
          controller: _reason,
          decoration: const InputDecoration(labelText: 'Reason'),
          maxLength: InputSettings.field(widget.reasonChars),
        ),
      ],
    ),
    actions: [
      TextButton(
        onPressed: () => Navigator.of(context).pop(),
        child: const Text('Cancel'),
      ),
      FilledButton(
        onPressed: () {
          final reason = _reason.text.trim();
          if (reason.isEmpty) return;
          Navigator.of(context).pop((_clearance, reason));
        },
        child: const Text('Lower'),
      ),
    ],
  );
}
