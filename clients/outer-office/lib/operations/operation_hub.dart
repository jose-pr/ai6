import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../access/access_page.dart';
import '../agents/agents_page.dart';
import '../audit/audit_page.dart';
import '../charges/charges_page.dart' show ChargeOfScope;
import '../main.dart';
import '../reports/reports_page.dart';
import '../roster/record_editor.dart';
import '../routes/oo_route.dart';
import '../shell/operation_names.dart';
import '../shell/operation_summary.dart';
import '../shell/oo_shell.dart' show OoPage;
import '../theme/oo_icon.dart';
import '../theme/oo_theme.dart';
import '../timeline/timeline_page.dart';
import '../widgets/oo_entity_hub.dart';
import 'operation_tree.dart';

/// The route of Operation [operationId]'s hub, on [tab] when given.
OoRoute operationHubRoute(String operationId, {String? tab}) =>
    const OoRoute(OoPage.operations)
        .withField('operation_id', operationId)
        .withField('tab', tab);

/// The tabs of an Operation's hub this person may see, in order: each shows only what the
/// person may read there.
List<String> operationHubTabs(
  MissionBoard board,
  UserOperationAccess operation,
) {
  final id = operation.operationId;
  return [
    'overview',
    'missions',
    'reports',
    if (operation.actions.contains('agent.read')) 'agents',
    if (board.canOpenCharges) 'charge',
    if (operation.actions.contains('access.read')) 'access',
    'memory',
    if (board.timelineOperations.contains(id) ||
        operation.actions.contains('audit.read'))
      'timeline',
    if (!board.demo && board.canReadRoster) 'configuration',
  ];
}

/// One Operation: its work, Reports, Agents, charge, access, memory, timeline and
/// configuration with what it inherits, each tab with an address of its own.
class OperationHub extends StatelessWidget {
  const OperationHub({
    required this.board,
    required this.operation,
    required this.route,
    required this.onRoute,
    required this.pages,
    super.key,
  });

  final MissionBoard board;
  final UserOperationAccess operation;

  /// An Operations route: `tab` picks the tab.
  final OoRoute route;
  final ValueChanged<OoRoute> onRoute;

  /// The pages this person may open; the overview links only to these.
  final List<OoPage> pages;

  String get _id => operation.operationId;

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    final routeHere = route.withField('operation_id', _id);
    final counts = <String, int>{};
    for (final mission in board.missionGroups()) {
      if (mission.operationId == _id) {
        counts.update(mission.state, (count) => count + 1, ifAbsent: () => 1);
      }
    }
    final working = counts['working'] ?? 0;
    final total = counts.values.fold(0, (sum, count) => sum + count);
    Widget chip(String key, IconData icon, String label, Color color) => Chip(
      key: ValueKey(key),
      avatar: Icon(icon, size: 15, color: color),
      label: Text(label),
      visualDensity: VisualDensity.compact,
      side: BorderSide(color: color),
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        OoEntityHeader(
          breadcrumb: [
            OoCrumb(
              'Operations',
              onTap: () => onRoute(const OoRoute(OoPage.operations)),
            ),
            OoCrumb(OperationNames.of(_id)),
          ],
          icon: const OoIcon(OoIconName.operations),
          title: OperationNames.of(_id),
          id: _id,
          chips: [
            chip(
              'hub-missions',
              Icons.work_outline,
              '$total Mission${total == 1 ? '' : 's'}'
                  '${working == 0 ? '' : ', $working working'}',
              working == 0 ? tokens.muted : tokens.success,
            ),
            for (final compartment in operation.compartments)
              chip(
                'hub-compartment-$compartment',
                Icons.shield_outlined,
                compartment,
                tokens.accent,
              ),
          ],
          actions: [
            if (board.canCreateMission(_id))
              OutlinedButton.icon(
                key: const ValueKey('hub-new-mission'),
                onPressed: () => onRoute(
                  const OoRoute(OoPage.newMission)
                      .withField('operation_id', _id),
                ),
                icon: const Icon(Icons.add, size: 18),
                label: const Text('New Mission'),
              ),
          ],
        ),
        Expanded(
          child: OoHubTabs(
            selected: route['tab'],
            onSelect: (tab) => onRoute(routeHere.withField('tab', tab)),
            tabs: [
              for (final tab in operationHubTabs(board, operation))
                switch (tab) {
                  'overview' => OoHubTab(
                    tab,
                    'Overview',
                    OperationSummary(
                      board: board,
                      operation: operation,
                      pages: pages,
                      onRoute: onRoute,
                    ),
                  ),
                  'missions' => OoHubTab(
                    tab,
                    'Missions',
                    OperationMissionsTab(
                      board: board,
                      operationId: _id,
                      onRoute: onRoute,
                    ),
                  ),
                  'reports' => OoHubTab(
                    tab,
                    'Reports',
                    ReportsPage(
                      board: board,
                      route: const OoRoute(OoPage.reports)
                          .withField('operation', [_id]),
                      onRoute: onRoute,
                    ),
                  ),
                  'agents' => OoHubTab(
                    tab,
                    'Agents and roles',
                    OoSubTabs(
                      tabs: [
                        OoHubTab(
                          'agents',
                          'Agents',
                          AgentsPage(
                            board: board,
                            route: const OoRoute(OoPage.agents)
                                .withField('tab', 'agents')
                                .withField('operation_id', _id),
                            onRoute: onRoute,
                          ),
                        ),
                        OoHubTab(
                          'roles',
                          'Roles',
                          AgentRolesPage(
                            board: board,
                            route: const OoRoute(OoPage.agents)
                                .withField('tab', 'roles')
                                .withField('operation_id', _id),
                            onRoute: onRoute,
                          ),
                        ),
                      ],
                    ),
                  ),
                  'charge' => OoHubTab(
                    tab,
                    'Charge',
                    ChargeOfScope(board: board, scope: 'operation:$_id'),
                  ),
                  'access' => OoHubTab(
                    tab,
                    'Access',
                    AccessPage(
                      board: board,
                      route: const OoRoute(OoPage.access)
                          .withField('operation_id', _id),
                      onRoute: onRoute,
                    ),
                  ),
                  'memory' => OoHubTab(
                    tab,
                    'Memory',
                    ReportsPage(
                      board: board,
                      route: const OoRoute(OoPage.reports)
                          .withField('operation', [_id])
                          .withField('report_kind', ['memory']),
                      onRoute: onRoute,
                    ),
                  ),
                  'timeline' => OoHubTab(
                    tab,
                    'Timeline and audit',
                    OoSubTabs(
                      tabs: [
                        if (board.timelineOperations.contains(_id))
                          OoHubTab(
                            'timeline',
                            'Timeline',
                            OperationTimelinePage(
                              board: board,
                              route: const OoRoute(OoPage.timeline)
                                  .withField('operation_id', _id),
                              onRoute: onRoute,
                              refreshEvery: board.limits.refresh.timeline,
                            ),
                          ),
                        if (board.demo ||
                            operation.actions.contains('audit.read'))
                          OoHubTab(
                            'audit',
                            'Audit',
                            AuditLogPage(
                              board: board,
                              route: const OoRoute(OoPage.audit)
                                  .withField('operation_id', _id),
                              onRoute: onRoute,
                            ),
                          ),
                      ],
                    ),
                  ),
                  _ => OoHubTab(
                    tab,
                    'Configuration',
                    OperationConfiguration(board: board, operationId: _id),
                  ),
                },
            ],
          ),
        ),
      ],
    );
  }
}

/// The Operation's Missions on the board, newest state first by the board's order, each opening
/// its page.
class OperationMissionsTab extends StatelessWidget {
  const OperationMissionsTab({
    required this.board,
    required this.operationId,
    required this.onRoute,
    super.key,
  });

  final MissionBoard board;
  final String operationId;
  final ValueChanged<OoRoute> onRoute;

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    final missions = [
      for (final mission in board.missionGroups())
        if (mission.operationId == operationId) mission,
    ];
    return ListView(
      padding: const EdgeInsets.fromLTRB(24, 8, 24, 24),
      children: [
        Wrap(
          spacing: 8,
          children: [
            TextButton(
              key: const ValueKey('operation-all-missions'),
              onPressed: () => onRoute(
                const OoRoute(OoPage.missions)
                    .withField('operation_id', operationId),
              ),
              child: const Text('Open in Missions'),
            ),
            TextButton(
              onPressed: () => onRoute(
                const OoRoute(OoPage.missions)
                    .withField('operation_id', operationId)
                    .withField('subtree', 'true'),
              ),
              child: const Text('With subordinate Operations'),
            ),
          ],
        ),
        if (missions.isEmpty)
          Padding(
            padding: const EdgeInsets.only(top: 12),
            child: Text(
              'No Missions of this Operation are on the board.',
              style: TextStyle(color: tokens.muted),
            ),
          ),
        for (final mission in missions)
          ListTile(
            key: ValueKey('operation-mission-${mission.missionId}'),
            contentPadding: EdgeInsets.zero,
            leading: OoStateMark(mission.state),
            title: Text(board.handleOf(operationId, mission.missionId)),
            subtitle: Text(mission.state),
            onTap: () => onRoute(
              const OoRoute(OoPage.missions)
                  .withField('operation_id', operationId)
                  .withField('mission_id', mission.missionId),
            ),
          ),
      ],
    );
  }
}

/// An Operation's own configuration and what it inherits: each key it resolves with and the
/// Operation that wrote it, a parent's marked "from P", and the record to edit.
class OperationConfiguration extends StatefulWidget {
  const OperationConfiguration({
    required this.board,
    required this.operationId,
    super.key,
  });

  final MissionBoard board;
  final String operationId;

  @override
  State<OperationConfiguration> createState() => _OperationConfigurationState();
}

class _OperationConfigurationState extends State<OperationConfiguration> {
  late Future<EffectiveOperationSummary> _effective = widget.board
      .effectiveOperation(widget.operationId);

  Future<void> _edit() async {
    final change = await showRecordEditor(
      context,
      board: widget.board,
      kind: 'operations',
      recordKey: widget.operationId,
    );
    if (change != null && mounted) {
      setState(
        () => _effective = widget.board.effectiveOperation(widget.operationId),
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    return ListView(
      padding: const EdgeInsets.all(24),
      children: [
        Text('CONFIGURATION', style: ooSectionLabel(context)),
        const SizedBox(height: 6),
        Text(
          'Each key this Operation resolves with, and the Operation that wrote it. '
          'A key a parent wrote shows "from" that parent; one written here shows none.',
          style: Theme.of(context).textTheme.bodySmall
              ?.copyWith(color: tokens.muted),
        ),
        const SizedBox(height: 12),
        FutureBuilder<EffectiveOperationSummary>(
          future: _effective,
          builder: (context, snapshot) => switch (snapshot) {
            AsyncSnapshot(data: final effective?) => EffectivePolicyView(
              effective: effective,
            ),
            AsyncSnapshot(hasError: true) => Text(
              snapshot.error is StateError
                  ? (snapshot.error! as StateError).message
                  : '${snapshot.error}',
            ),
            _ => const LinearProgressIndicator(),
          },
        ),
        const SizedBox(height: 16),
        Align(
          alignment: Alignment.centerLeft,
          child: OutlinedButton.icon(
            key: const ValueKey('operation-edit-record'),
            onPressed: () => unawaited(_edit()),
            icon: const Icon(Icons.tune),
            label: Text(
              widget.board.canManageRoster
                  ? "Edit ${widget.operationId}'s record"
                  : "View ${widget.operationId}'s record",
            ),
          ),
        ),
      ],
    );
  }
}
