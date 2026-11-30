import 'operation_names.dart';

import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../access/access_words.dart';
import '../main.dart';
import '../operations/operation_tree.dart';
import '../routes/oo_filters.dart';
import '../roster/record_editor.dart';
import '../routes/oo_record_home.dart';
import '../routes/oo_route.dart';
import 'oo_empty.dart';
import 'oo_link.dart';
import '../operations/operation_hub.dart';
import '../widgets/oo_entity_hub.dart';
import 'oo_shell.dart' show OoPage;
import '../theme/oo_icon.dart';
import '../theme/oo_tokens.dart';

/// The Operations open to the person, each with its Missions on the board counted by state;
/// the route's `operation_id` shows only that one.
///
/// Operations stand under their visible parent, collapsible; a parent's card also counts the
/// working and queued Missions of its whole subtree.
class OperationsPage extends StatefulWidget {
  const OperationsPage({
    required this.board,
    required this.route,
    required this.onRoute,
    required this.pages,
    super.key,
  });

  final MissionBoard board;
  final OoRoute route;
  final ValueChanged<OoRoute> onRoute;

  /// The pages this person may open; the summary links only to these.
  final List<OoPage> pages;

  @override
  State<OperationsPage> createState() => _OperationsPageState();
}

class _OperationsPageState extends State<OperationsPage>
    with RecordActions<OperationsPage> {
  @override
  MissionBoard get recordBoard => widget.board;

  @override
  String get recordKind => 'operations';

  // The Operations shown come from the profile the board keeps fresh.
  @override
  Future<void> recordsChanged() async {}

  @override
  void initState() {
    super.initState();
    unawaited(checkRecordsTakeEdits());
  }

  /// What leads the page: adding an Operation, and what the last change came to.
  Widget _actions() {
    final note = recordReachNote();
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: 8,
      children: [
        Wrap(
          spacing: 8,
          children: [
            if (canChangeRecords)
              FilledButton.icon(
                onPressed: () => unawaited(editRecord()),
                icon: const Icon(Icons.add),
                label: const Text('Add Operation'),
              ),
            if (board.canReadRoster)
              TextButton(
                onPressed: () => onRoute(OoRecordHome.operation.route()),
                child: const Text('Operation configuration'),
              ),
          ],
        ),
        ?note,
      ],
    );
  }

  /// The Operations whose subordinates are folded away.
  final _collapsed = <String>{};

  MissionBoard get board => widget.board;
  OoRoute get route => widget.route;
  ValueChanged<OoRoute> get onRoute => widget.onRoute;

  @override
  Widget build(BuildContext context) {
    final open = board.userSession?.operations ?? const [];
    final selected = route['operation_id'];
    final operations = [
      for (final operation in open)
        if (selected == null || operation.operationId == selected) operation,
    ];
    if (selected != null) {
      return OoMasterDetail(
        placeholder: 'Pick an Operation to open its page.',
        list: _OperationRows(
          nodes: operationTree(open),
          selected: selected,
          onPick: (id) => onRoute(route.withField('operation_id', id)),
        ),
        detail: operations.isEmpty
            ? Center(
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Text('Operation $selected is not open to this account.'),
                    TextButton(
                      onPressed: () =>
                          onRoute(const OoRoute(OoPage.operations)),
                      child: const Text('Operations'),
                    ),
                  ],
                ),
              )
            : OperationHub(
                // Another Operation opens its own tabs.
                key: ValueKey(selected),
                board: board,
                operation: operations.single,
                route: route,
                onRoute: onRoute,
                pages: widget.pages,
              ),
      );
    }
    if (operations.isEmpty) {
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Padding(padding: const EdgeInsets.all(20), child: _actions()),
          const Expanded(
            child: OoEmptyState(
              icon: OoIconName.operations,
              backdrop: true,
              title: 'No Operations are open to this account.',
              body:
                  'An Operation is a project and its policy, and the Missions run under it. A '
                  'controller grants access to one, and someone who manages the roster can add one '
                  'here.',
            ),
          ),
        ],
      );
    }
    final missions = board.missionGroups();
    final rows = <(OperationNode, int)>[];
    void walk(List<OperationNode> nodes, int depth) {
      for (final node in nodes) {
        rows.add((node, depth));
        if (!_collapsed.contains(node.operationId)) {
          walk(node.children, depth + 1);
        }
      }
    }

    walk(operationTree(operations), 0);
    return ListView.separated(
      padding: const EdgeInsets.all(24),
      itemCount: rows.length + 1,
      separatorBuilder: (_, index) =>
          SizedBox(height: index == 0 && !route.filtered ? 0 : 12),
      itemBuilder: (context, index) {
        if (index == 0) {
          return Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            spacing: 8,
            children: [
              _actions(),
              OoFilterBar(
                route: route,
                onRoute: onRoute,
                padding: EdgeInsets.zero,
              ),
            ],
          );
        }
        final (node, depth) = rows[index - 1];
        final operation = node.access;
        final counts = <String, int>{};
        final below = {...node.subtree};
        var working = 0;
        var queued = 0;
        for (final mission in missions) {
          if (!below.contains(mission.operationId)) continue;
          if (mission.operationId == operation.operationId) {
            counts.update(
              mission.state,
              (count) => count + 1,
              ifAbsent: () => 1,
            );
          }
          if (mission.state == 'working') working++;
          if (mission.state == 'queued') queued++;
        }
        final folded = _collapsed.contains(operation.operationId);
        return Padding(
          padding: EdgeInsets.only(left: 28.0 * depth),
          child: _OperationCard(
            operation: operation,
            counts: counts,
            subordinates: node.children.length,
            subtreeWorking: working,
            subtreeQueued: queued,
            folded: node.children.isNotEmpty ? folded : null,
            onToggle: () => setState(() {
              if (!_collapsed.remove(operation.operationId)) {
                _collapsed.add(operation.operationId);
              }
            }),
            onSubtree: () => onRoute(
              OoRoute(OoPage.missions)
                  .withField('operation_id', operation.operationId)
                  .withField('subtree', 'true'),
            ),
            onAccess: operation.actions.contains('access.read')
                ? () => onRoute(
                    OoRoute(OoPage.access)
                        .withField('operation_id', operation.operationId),
                  )
                : null,
            onCompartment: (compartment) => onRoute(
              OoRoute(OoPage.compartments)
                  .withField('compartment_id', compartment),
            ),
            onEdit: canChangeRecords
                ? () => unawaited(editRecord(operation.operationId))
                : null,
            onRemove: canChangeRecords
                ? () => unawaited(removeRecord(operation.operationId))
                : null,
          ),
        );
      },
    );
  }
}

class _OperationCard extends StatelessWidget {
  const _OperationCard({
    required this.operation,
    required this.counts,
    required this.subordinates,
    required this.subtreeWorking,
    required this.subtreeQueued,
    required this.folded,
    required this.onToggle,
    required this.onSubtree,
    required this.onAccess,
    required this.onCompartment,
    this.onEdit,
    this.onRemove,
  });

  final UserOperationAccess operation;

  /// Opens a compartment that gives this person something here.
  final ValueChanged<String> onCompartment;

  /// Opens its record's form, and removes the record; `null` without `roster.manage`.
  final VoidCallback? onEdit;
  final VoidCallback? onRemove;

  /// Opens the Operation's own access policy; `null` without `access.read` there.
  final VoidCallback? onAccess;

  /// The Operations directly under it, and the working and queued Missions of it and all
  /// beneath it.
  final int subordinates;
  final int subtreeWorking;
  final int subtreeQueued;

  /// Whether its subordinates are folded away; `null` when it has none.
  final bool? folded;
  final VoidCallback onToggle;
  final VoidCallback onSubtree;

  /// Missions by state.
  final Map<String, int> counts;

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    final text = Theme.of(context).textTheme;
    final total = counts.values.fold(0, (sum, count) => sum + count);
    return Card(
      child: Padding(
        padding: const EdgeInsets.all(18),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Row(
              children: [
                if (folded case final folded?)
                  IconButton(
                    tooltip: folded
                        ? "Show ${operation.operationId}'s subordinates"
                        : "Hide ${operation.operationId}'s subordinates",
                    onPressed: onToggle,
                    icon: Icon(
                      folded ? Icons.chevron_right : Icons.expand_more,
                    ),
                  ),
                IconTheme.merge(
                  data: IconThemeData(color: tokens.accent, size: 20),
                  child: const OoIcon(OoIconName.operations),
                ),
                const SizedBox(width: 10),
                Expanded(
                  child: Align(
                    alignment: Alignment.centerLeft,
                    child: OoLink(
                      'Operation ${OperationNames.of(operation.operationId)}',
                      route: OoLinkTo.operation(operation.operationId),
                      style: text.titleMedium,
                    ),
                  ),
                ),
                Text(
                  '$total Mission${total == 1 ? '' : 's'}',
                  style: text.labelMedium,
                ),
                if (onEdit != null)
                  IconButton(
                    tooltip: 'Edit ${operation.operationId}',
                    onPressed: onEdit,
                    icon: const Icon(Icons.edit_outlined),
                  ),
                if (onRemove != null)
                  IconButton(
                    tooltip: 'Remove ${operation.operationId}',
                    onPressed: onRemove,
                    icon: const Icon(Icons.delete_outline),
                  ),
              ],
            ),
            if (operation.compartments.isNotEmpty) ...[
              const SizedBox(height: 8),
              Wrap(
                spacing: 8,
                children: [
                  for (final compartment in operation.compartments)
                    ActionChip(
                      key: Key('compartment-chip-$compartment'),
                      label: Text(compartment),
                      tooltip: 'Compartment $compartment gives you access here',
                      onPressed: () => onCompartment(compartment),
                    ),
                ],
              ),
            ],
            if (subordinates > 0) ...[
              const SizedBox(height: 8),
              Row(
                children: [
                  Expanded(
                    child: Text(
                      '$subordinates subordinate Operation'
                      '${subordinates == 1 ? '' : 's'} · whole subtree: '
                      '$subtreeWorking working, $subtreeQueued queued',
                      style: text.bodySmall,
                    ),
                  ),
                  TextButton(
                    onPressed: onSubtree,
                    child: const Text('Subtree Missions'),
                  ),
                ],
              ),
            ],
            if (onAccess != null)
              Align(
                alignment: Alignment.centerLeft,
                child: TextButton(
                  onPressed: onAccess,
                  child: const Text('Access'),
                ),
              ),
            if (counts.isNotEmpty) ...[
              const SizedBox(height: 12),
              Wrap(
                spacing: 8,
                runSpacing: 8,
                children: [
                  for (final state in boardStates)
                    if (counts[state] case final count?)
                      ActionChip(
                        avatar: OoStateMark(state),
                        label: Text('$state $count'),
                        visualDensity: VisualDensity.compact,
                        tooltip:
                            'The $state Missions of ${operation.operationId}',
                        onPressed: OoLinks.opener(
                          context,
                          OoLinkTo.missions(
                            operation: operation.operationId,
                            states: [state],
                          ),
                        ),
                      ),
                ],
              ),
            ],
            const SizedBox(height: 10),
            Text(
              'Your access',
              style: text.labelMedium?.copyWith(color: tokens.muted),
            ),
            const SizedBox(height: 2),
            OoAccessSummary(operation.actions),
          ],
        ),
      ),
    );
  }
}

/// The Operations beside an open hub, one row each under its parent; a row opens that
/// Operation on the same tab.
class _OperationRows extends StatelessWidget {
  const _OperationRows({
    required this.nodes,
    required this.selected,
    required this.onPick,
  });

  final List<OperationNode> nodes;
  final String selected;
  final ValueChanged<String> onPick;

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    final text = Theme.of(context).textTheme;
    final rows = <(OperationNode, int)>[];
    void walk(List<OperationNode> level, int depth) {
      for (final node in level) {
        rows.add((node, depth));
        walk(node.children, depth + 1);
      }
    }

    walk(nodes, 0);
    return ListView(
      padding: const EdgeInsets.fromLTRB(16, 12, 16, 12),
      children: [
        for (final (node, depth) in rows)
          Padding(
            padding: EdgeInsets.only(left: 20.0 * depth, bottom: 8),
            child: Card(
              key: ValueKey('operation-row-${node.operationId}'),
              color: node.operationId == selected ? tokens.raised : null,
              child: InkWell(
                onTap: () => onPick(node.operationId),
                child: Padding(
                  padding: const EdgeInsets.all(12),
                  child: Row(
                    children: [
                      IconTheme.merge(
                        data: IconThemeData(color: tokens.accent, size: 18),
                        child: const OoIcon(OoIconName.operations),
                      ),
                      const SizedBox(width: 8),
                      Expanded(
                        child: Text(
                          OperationNames.of(node.operationId),
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: text.titleSmall,
                        ),
                      ),
                    ],
                  ),
                ),
              ),
            ),
          ),
      ],
    );
  }
}
