import 'package:material_ui/material_ui.dart';

import '../main.dart';
import 'operation_names.dart';

/// The Mission states a Delete is offered in: the work is over, and nothing runs. The gateway
/// refuses any other, and a Mission whose Run is live, in its own words.
const settledMissionStates = {'done', 'failed', 'blown', 'abandoned'};

/// Deletes a settled Mission with everything kept by it, after a confirmation that says what
/// goes. Without `mission.delete` the action shows disabled with what it needs; a Mission that
/// is not settled shows disabled with why.
class DeleteMissionButton extends StatelessWidget {
  const DeleteMissionButton({
    required this.board,
    required this.operationId,
    required this.missionId,
    required this.state,
    required this.runs,
    required this.onDeleted,
    super.key,
  });

  final MissionBoard board;
  final String operationId;

  /// The Mission's UID.
  final String missionId;

  /// How the Mission stands, as the board shows it.
  final String? state;

  /// How many Runs the Mission has recorded.
  final int runs;

  /// Called once the Mission is deleted, to leave its page.
  final VoidCallback onDeleted;

  @override
  Widget build(BuildContext context) {
    final permitted = board.canDeleteMission(operationId) && !board.demo;
    final settled = settledMissionStates.contains(state);
    final allowed = permitted && settled;
    final button = TextButton.icon(
      onPressed: allowed
          ? () async {
              final deleted = await showDialog<bool>(
                context: context,
                builder: (_) => DeleteMissionDialog(
                  board: board,
                  operationId: operationId,
                  missionId: missionId,
                  runs: runs,
                ),
              );
              if (deleted ?? false) onDeleted();
            }
          : null,
      icon: const Icon(Icons.delete_outline, size: 18),
      label: const Text('Delete'),
    );
    if (allowed) return button;
    return Tooltip(
      message: board.demo
          ? 'Deleting is unavailable in preview'
          : !permitted
          ? 'Needs mission.delete in Operation ${OperationNames.of(operationId)}'
          : 'Only a done or failed Mission can be deleted',
      child: button,
    );
  }
}

/// Names what a delete takes, and sends it when the person confirms; a refusal shows in
/// Universal Exports' own words.
class DeleteMissionDialog extends StatefulWidget {
  const DeleteMissionDialog({
    required this.board,
    required this.operationId,
    required this.missionId,
    required this.runs,
    super.key,
  });

  final MissionBoard board;
  final String operationId;
  final String missionId;
  final int runs;

  @override
  State<DeleteMissionDialog> createState() => _DeleteMissionDialogState();
}

class _DeleteMissionDialogState extends State<DeleteMissionDialog> {
  String? _refused;
  bool _sending = false;

  /// The Mission's revision as it stood when this confirmation opened: the delete names it, so
  /// it is refused if someone changed the Mission meanwhile.
  late final Future<int?> _revision = widget.board.missionRevision(
    widget.operationId,
    widget.missionId,
  );

  @override
  void initState() {
    super.initState();
    _revision.then((_) {}, onError: (_) {});
  }

  Future<void> _send() async {
    setState(() {
      _sending = true;
      _refused = null;
    });
    try {
      await widget.board.deleteMission(
        operationId: widget.operationId,
        missionId: widget.missionId,
        ifRevision: await _revision,
      );
      if (mounted) Navigator.of(context).pop(true);
    } on GatewayRefused catch (refusal) {
      if (mounted) setState(() => _refused = refusal.message);
    } on Object {
      if (mounted) {
        setState(() => _refused = 'Universal Exports could not be reached.');
      }
    } finally {
      if (mounted) setState(() => _sending = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final handle = widget.board.handleOf(widget.operationId, widget.missionId);
    final runs = widget.runs;
    return AlertDialog(
      title: Text('Delete Mission $handle?'),
      content: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            'This deletes the Mission${runs == 0 ? '' : ' and its $runs ${runs == 1 ? 'Run' : 'Runs'}'}, '
            'with their final reports, harness contexts, ledger, usage, reviews, '
            'linked issues and green ink requests. It cannot be undone.',
          ),
          const SizedBox(height: 8),
          const Text(
            'The handle is never given again, and the audit log keeps the record '
            'that it existed.',
          ),
          if (_refused case final refused?) ...[
            const SizedBox(height: 12),
            Text(
              refused,
              key: const ValueKey('delete-refused'),
              style: TextStyle(color: Theme.of(context).colorScheme.error),
            ),
          ],
        ],
      ),
      actions: [
        TextButton(
          onPressed: _sending ? null : () => Navigator.of(context).pop(false),
          child: const Text('Cancel'),
        ),
        FilledButton(
          onPressed: _sending ? null : _send,
          child: const Text('Delete'),
        ),
      ],
    );
  }
}

/// Deletes one ended Run of a Mission, after a confirmation. Its Mission stays.
class DeleteRunButton extends StatelessWidget {
  const DeleteRunButton({
    required this.board,
    required this.operationId,
    required this.missionId,
    required this.runId,
    required this.status,
    super.key,
  });

  final MissionBoard board;
  final String operationId;
  final String missionId;

  /// AI6's ID for the Run.
  final String runId;

  /// `active`, `parked`, `ended` or `lost`.
  final String status;

  @override
  Widget build(BuildContext context) {
    final permitted = board.canDeleteRun(operationId) && !board.demo;
    final ended = status == 'ended' || status == 'lost';
    final allowed = permitted && ended;
    final button = TextButton.icon(
      key: ValueKey(('delete-run', runId)),
      onPressed: allowed ? () => _confirm(context) : null,
      icon: const Icon(Icons.delete_outline, size: 18),
      label: const Text('Delete Run'),
    );
    if (allowed) return button;
    return Tooltip(
      message: board.demo
          ? 'Deleting is unavailable in preview'
          : !permitted
          ? 'Needs run.delete in Operation ${OperationNames.of(operationId)}'
          : 'Only an ended Run can be deleted',
      child: button,
    );
  }

  Future<void> _confirm(BuildContext context) async {
    final messenger = ScaffoldMessenger.maybeOf(context);
    final sure = await showDialog<bool>(
      context: context,
      builder: (dialog) => AlertDialog(
        title: const Text('Delete this Run?'),
        content: const Text(
          'This deletes the Run with its final report, harness context and '
          'share of the Mission\'s usage. The Mission stays. It cannot be undone.',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(dialog).pop(false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(dialog).pop(true),
            child: const Text('Delete'),
          ),
        ],
      ),
    );
    if (!(sure ?? false)) return;
    try {
      await board.deleteRun(
        operationId: operationId,
        missionId: missionId,
        runId: runId,
      );
    } on GatewayRefused catch (refusal) {
      messenger?.showSnackBar(SnackBar(content: Text(refusal.message)));
    } on Object {
      messenger?.showSnackBar(
        const SnackBar(
          content: Text('Universal Exports could not be reached.'),
        ),
      );
    }
  }
}
