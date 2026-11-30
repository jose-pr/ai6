import 'dart:async';
import 'dart:convert';

import 'package:material_ui/material_ui.dart';

import '../main.dart';
import '../pools/pools_page.dart';
import '../roster/record_editor.dart';
import '../roster/roster_page.dart';
import '../routes/oo_route.dart';
import '../routes/oo_scope.dart';
import '../shell/oo_shell.dart' show OoPage;
import '../shell/operation_names.dart';
import '../theme/oo_icon.dart';
import '../theme/oo_theme.dart';
import '../widgets/oo_entity_hub.dart';
import 'agent_changes.dart';
import 'agents_page.dart';
import 'scorecard.dart';

/// The codename of Moneypenny's Agent: she belongs to no Operation, so she has no standing, no
/// scorecard and no Missions of her own, and her routes are read from the roster.
const moneypennyAgent = 'moneypenny';

/// The route of Agent [agent]'s hub, on [tab] when given.
OoRoute agentHubRoute(String agent, {String? tab, String? operation}) =>
    const OoRoute(OoPage.agents)
        .withField('agent', agent)
        .withField('operation_id', operation)
        .withField('tab', tab);

/// The tabs of an Agent's hub this person may see, in order: each shows only what the person
/// may read there.
List<String> agentHubTabs(MissionBoard board, String agent) {
  final assistant = agent == moneypennyAgent;
  return [
    if (!assistant) 'standing',
    'routes',
    if (!assistant &&
        board.agentOperations.any(
          (operation) => board.canReadScorecard(operation),
        ))
      'scorecard',
    if (board.canReadRecords('loadouts')) 'loadout',
    if (!assistant) 'missions',
    if (board.canReadRoster) 'configuration',
  ];
}

/// The Agents page: the table of Agents (with Moneypenny pinned first) until one is named by
/// the route's `agent`, then that Agent's hub beside a list of the Agents.
class AgentsHost extends StatelessWidget {
  const AgentsHost({
    required this.board,
    required this.route,
    required this.onRoute,
    required this.table,
    super.key,
  });

  final MissionBoard board;

  /// An Agents route: `agent` opens a hub, `tab` picks its tab.
  final OoRoute route;
  final ValueChanged<OoRoute> onRoute;

  /// The Agents and Roles tabs, shown when no Agent is open.
  final Widget table;

  @override
  Widget build(BuildContext context) {
    final agent = route['agent'];
    if (agent == null) {
      final listing = route['tab'] != 'roles';
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (listing && board.moneypennyServed)
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 8, 16, 0),
              child: _AgentTile(
                agent: moneypennyAgent,
                subtitle: 'The assistant: in no Operation, her routes are hers',
                onTap: () => onRoute(agentHubRoute(moneypennyAgent)),
              ),
            ),
          Expanded(child: table),
        ],
      );
    }
    return OoMasterDetail(
      placeholder: 'Pick an Agent to open its page.',
      list: _AgentRows(
        board: board,
        selected: agent,
        onPick: (picked) => onRoute(agentHubRoute(picked)),
      ),
      detail: AgentHub(
        // Another Agent opens its own tabs.
        key: ValueKey(agent),
        board: board,
        agent: agent,
        route: route,
        onRoute: onRoute,
      ),
    );
  }
}

class _AgentTile extends StatelessWidget {
  const _AgentTile({
    required this.agent,
    required this.onTap,
    this.subtitle,
    this.selected = false,
  });

  final String agent;
  final String? subtitle;
  final bool selected;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) => ListTile(
    key: ValueKey('agent-row-$agent'),
    selected: selected,
    leading: Icon(
      agent == moneypennyAgent ? Icons.support_agent : Icons.badge_outlined,
    ),
    title: Text(agent),
    subtitle: subtitle == null ? null : Text(subtitle!),
    onTap: onTap,
  );
}

/// The Agents of every Operation the person may read, Moneypenny pinned first.
class _AgentRows extends StatefulWidget {
  const _AgentRows({
    required this.board,
    required this.selected,
    required this.onPick,
  });

  final MissionBoard board;
  final String selected;
  final ValueChanged<String> onPick;

  @override
  State<_AgentRows> createState() => _AgentRowsState();
}

class _AgentRowsState extends State<_AgentRows> {
  List<String> _names = const [];

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  Future<void> _load() async {
    final read = await readEach(
      widget.board.agentOperations,
      widget.board.loadAgents,
      const <(String, AgentSummary)>[],
    );
    if (!mounted) return;
    setState(
      () => _names = {
        for (final (_, agent) in read.rows) agent.agent,
      }.where((name) => name != moneypennyAgent).toList()..sort(),
    );
  }

  @override
  Widget build(BuildContext context) => ListView(
    children: [
      if (widget.board.moneypennyServed)
        _AgentTile(
          agent: moneypennyAgent,
          selected: widget.selected == moneypennyAgent,
          onTap: () => widget.onPick(moneypennyAgent),
        ),
      for (final name in _names)
        _AgentTile(
          agent: name,
          selected: widget.selected == name,
          onTap: () => widget.onPick(name),
        ),
    ],
  );
}

/// One Agent: its standing and clearance per Operation, routes and quota, scorecard, loadout,
/// Missions and records, each tab with an address of its own.
class AgentHub extends StatefulWidget {
  const AgentHub({
    required this.board,
    required this.agent,
    required this.route,
    required this.onRoute,
    super.key,
  });

  final MissionBoard board;
  final String agent;

  /// An Agents route: `tab` picks the tab.
  final OoRoute route;
  final ValueChanged<OoRoute> onRoute;

  @override
  State<AgentHub> createState() => _AgentHubState();
}

class _AgentHubState extends State<AgentHub> {
  /// The Agent as each Operation reads it.
  List<(String, AgentSummary)> _reads = const [];
  Map<String, String> _failed = const {};
  bool _loading = true;

  MissionBoard get board => widget.board;
  String get _id => widget.agent;
  bool get _assistant => _id == moneypennyAgent;
  List<String> get _operations =>
      OoScope(widget.route, board.agentOperations).shown;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  Future<void> _load() async {
    if (_assistant) {
      setState(() => _loading = false);
      return;
    }
    setState(() => _loading = true);
    final read = await readEach(_operations, board.loadAgents, _reads);
    if (!mounted) return;
    setState(() {
      _reads = [
        for (final (operation, agent) in read.rows)
          if (agent.agent == _id) (operation, agent),
      ];
      _failed = read.failed;
      _loading = false;
    });
  }

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    final routeHere = widget.route.withField('agent', _id);
    Widget chip(String key, IconData icon, String label, Color color) => Chip(
      key: ValueKey(key),
      avatar: Icon(icon, size: 15, color: color),
      label: Text(label),
      visualDensity: VisualDensity.compact,
      side: BorderSide(color: color),
    );
    final clearances = {for (final (_, agent) in _reads) ?agent.clearance}
        .toList();
    final held = _reads.any((read) => read.$2.holds.isNotEmpty);
    final retired = _reads.any(
      (read) => read.$2.retirement?.status == 'retired',
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        OoEntityHeader(
          breadcrumb: [
            OoCrumb(
              'Agents',
              onTap: () => widget.onRoute(const OoRoute(OoPage.agents)),
            ),
            OoCrumb(_id),
          ],
          icon: const OoIcon(OoIconName.agents),
          title: _id,
          chips: [
            if (_assistant)
              chip(
                'hub-assistant',
                Icons.support_agent,
                'Assistant',
                tokens.accent,
              ),
            for (final clearance in clearances)
              chip(
                'hub-clearance-$clearance',
                Icons.verified_user_outlined,
                'Clearance $clearance',
                tokens.accent,
              ),
            if (held)
              chip(
                'hub-held',
                Icons.pause_circle_outline,
                'Held',
                tokens.danger,
              ),
            if (retired)
              chip('hub-retired', Icons.event_busy, 'Retired', tokens.muted),
          ],
          actions: [
            IconButton(
              tooltip: 'Read again',
              onPressed: () => unawaited(_load()),
              icon: const Icon(Icons.refresh),
            ),
          ],
        ),
        Expanded(
          child: OoHubTabs(
            selected: widget.route['tab'],
            onSelect: (tab) => widget.onRoute(routeHere.withField('tab', tab)),
            tabs: [
              for (final tab in agentHubTabs(board, _id))
                switch (tab) {
                  'standing' => OoHubTab(
                    tab,
                    'Standing',
                    AgentStanding(
                      board: board,
                      reads: _reads,
                      failed: _failed,
                      loading: _loading,
                      changed: _load,
                    ),
                  ),
                  'routes' => OoHubTab(
                    tab,
                    'Routes and quota',
                    AgentRoutes(
                      key: ValueKey('routes-${_reads.length}'),
                      board: board,
                      agent: _id,
                      reads: _reads,
                      changed: _load,
                    ),
                  ),
                  'scorecard' => OoHubTab(
                    tab,
                    'Scorecard',
                    AgentScorecardTab(
                      board: board,
                      agent: _id,
                      operations: _operations,
                    ),
                  ),
                  'loadout' => OoHubTab(
                    tab,
                    'Loadout and MCP',
                    AgentLoadout(board: board, agent: _id),
                  ),
                  'missions' => OoHubTab(
                    tab,
                    'Missions and reviews',
                    AgentMissions(
                      board: board,
                      agent: _id,
                      onRoute: widget.onRoute,
                    ),
                  ),
                  _ => OoHubTab(
                    tab,
                    'Configuration',
                    AgentConfiguration(board: board, agent: _id),
                  ),
                },
            ],
          ),
        ),
      ],
    );
  }
}

/// The Agent's clearance, record and holds in each Operation, with the changes a person may
/// make there.
class AgentStanding extends StatefulWidget {
  const AgentStanding({
    required this.board,
    required this.reads,
    required this.failed,
    required this.loading,
    required this.changed,
    super.key,
  });

  final MissionBoard board;
  final List<(String, AgentSummary)> reads;
  final Map<String, String> failed;
  final bool loading;

  /// Called after a change, to read the Agent again.
  final Future<void> Function() changed;

  @override
  State<AgentStanding> createState() => _AgentStandingState();
}

class _AgentStandingState extends State<AgentStanding> {
  bool _changing = false;

  Future<void> _change(Future<bool> Function() change) async {
    setState(() => _changing = true);
    try {
      if (await change()) await widget.changed();
    } finally {
      if (mounted) setState(() => _changing = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    final board = widget.board;
    if (widget.reads.isEmpty) {
      if (widget.loading) {
        return const Center(child: CircularProgressIndicator());
      }
      return Padding(
        padding: const EdgeInsets.all(24),
        child: Text(
          widget.failed.isEmpty
              ? 'This Agent is not posted to an Operation this account may read.'
              : widget.failed.values.join('\n'),
          style: TextStyle(color: tokens.muted),
        ),
      );
    }
    return ListView(
      padding: const EdgeInsets.fromLTRB(24, 8, 24, 24),
      children: [
        for (final (operation, agent) in widget.reads)
          Card(
            key: ValueKey('standing-$operation'),
            child: Padding(
              padding: const EdgeInsets.all(16),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                spacing: 4,
                children: [
                  Text(
                    OperationNames.of(operation),
                    style: Theme.of(context).textTheme.titleMedium,
                  ),
                  Text(
                    agent.clearance == null
                        ? 'No clearance is recorded.'
                        : agent.configuredClearance != null &&
                              agent.configuredClearance != agent.clearance
                        ? 'Works at ${agent.clearance} (configured ${agent.configuredClearance})'
                        : 'Works at ${agent.clearance}',
                  ),
                  Text(agent.operation.label),
                  if (agent.everyOperation.quarantined > 0)
                    Text(
                      '${agent.everyOperation.quarantined} quarantined in every Operation',
                    ),
                  if (!agent.posted) const Text('Not posted to this Operation'),
                  if (agent.retirement case final retirement?)
                    Text(retirement.label),
                  if (agent.grantUnreadable)
                    Text(
                      'Clearance grant unreadable: Stations work it at desk',
                      style: TextStyle(color: tokens.danger),
                    ),
                  if (agent.grant case final grant?) Text(grant.label),
                  if (agent.promotion case final promotion?)
                    Text('Promotion to $promotion awaits green ink'),
                  for (final hold in agent.holds)
                    Row(
                      children: [
                        Icon(
                          Icons.pause_circle_outline,
                          color: tokens.danger,
                          size: 18,
                        ),
                        const SizedBox(width: 6),
                        Flexible(child: Text(hold.label)),
                        if (_canChange(board, operation) && !_changing)
                          TextButton(
                            key: ValueKey('lift-${hold.label}'),
                            onPressed: () => unawaited(
                              _change(
                                () => liftAgentHold(
                                  context,
                                  board,
                                  operation,
                                  agent,
                                  hold,
                                ),
                              ),
                            ),
                            child: const Text('Lift hold'),
                          ),
                      ],
                    ),
                  if (_canChange(board, operation) && !_changing)
                    Wrap(
                      spacing: 8,
                      children: [
                        if (agent.grant != null)
                          TextButton(
                            onPressed: () => unawaited(
                              _change(
                                () => restoreAgentClearance(
                                  context,
                                  board,
                                  operation,
                                  agent,
                                ),
                              ),
                            ),
                            child: const Text('Restore configured clearance'),
                          ),
                        if (agent.lowerClearances.isNotEmpty)
                          TextButton(
                            onPressed: () => unawaited(
                              _change(
                                () => lowerAgentClearance(
                                  context,
                                  board,
                                  operation,
                                  agent,
                                ),
                              ),
                            ),
                            child: const Text('Lower clearance'),
                          ),
                      ],
                    ),
                ],
              ),
            ),
          ),
      ],
    );
  }

  bool _canChange(MissionBoard board, String operation) =>
      !board.demo && board.canConfigureAgentRoles(operation);
}

/// One route of an Agent: what its record says and the hold on it, if any.
@immutable
class _RouteRow {
  const _RouteRow(this.handler, this.model, this.pool, this.operation);

  final String? handler;
  final String? model;
  final String? pool;

  /// The Operation that read it; `null` for Moneypenny's, which belong to none.
  final String? operation;
}

/// A route's account: what the pool says of its limit and quota windows.
String poolAccountLine(PoolAccountSummary account) => [
  account.account,
  account.runs,
  for (final window in account.windows) window.label,
  ?account.limitedLabel,
].join(' · ');

/// Each route of the Agent, the hold on it and, when it draws from a pool, the limit and
/// quota of the pool's accounts. Moneypenny's routes are her roster record's and her pool
/// accounts the ones no Operation draws from.
class AgentRoutes extends StatefulWidget {
  const AgentRoutes({
    required this.board,
    required this.agent,
    required this.reads,
    required this.changed,
    super.key,
  });

  final MissionBoard board;
  final String agent;
  final List<(String, AgentSummary)> reads;
  final Future<void> Function() changed;

  @override
  State<AgentRoutes> createState() => _AgentRoutesState();
}

class _AgentRoutesState extends State<AgentRoutes> {
  List<_RouteRow> _routes = const [];

  /// Each pool's accounts, by the Operation that read them (`null`: Moneypenny's).
  Map<String?, List<PoolAccountSummary>> _pools = const {};
  String? _error;
  String? _poolsNote;
  bool _loading = true;
  bool _changing = false;

  bool get _assistant => widget.agent == moneypennyAgent;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  Future<void> _load() async {
    final routes = <_RouteRow>[];
    final pools = <String?, List<PoolAccountSummary>>{};
    String? error;
    String? note;
    if (_assistant) {
      try {
        final records = await widget.board.loadRoster('agents');
        final record = records.records
            .where((record) => record.key == moneypennyAgent)
            .firstOrNull;
        if (record == null) {
          error = 'No roster record names her Agent, so she has no routes.';
        }
        for (final route
            in (record?.definition['route'] as List<dynamic>?) ?? const []) {
          final map = route as Map<String, dynamic>;
          routes.add(
            _RouteRow(
              map['handler'] as String?,
              map['model'] as String?,
              map['pool'] as String?,
              null,
            ),
          );
        }
      } on ReadForbidden {
        error = 'This account may not read the roster, where her routes are.';
      } on StateError catch (failure) {
        error = failure.message;
      }
      try {
        pools[null] = await widget.board.loadAssistantPools();
      } on ReadForbidden {
        note = 'Their limits are not open to this account.';
      } on StateError catch (failure) {
        note = failure.message;
      }
    } else {
      for (final (operation, agent) in widget.reads) {
        for (final route in agent.routes) {
          routes.add(
            _RouteRow(route.handler, route.model, route.pool, operation),
          );
        }
        try {
          pools[operation] = await widget.board.loadPools(operation);
        } on ReadForbidden {
          note = 'Some pools\' limits are not open to this account.';
        } on StateError catch (failure) {
          note = failure.message;
        }
      }
    }
    if (!mounted) return;
    setState(() {
      _routes = routes;
      _pools = pools;
      _error = error;
      _poolsNote = note;
      _loading = false;
    });
  }

  AgentSummary? _agentIn(String? operation) => widget.reads
      .where((read) => read.$1 == operation)
      .map((read) => read.$2)
      .firstOrNull;

  bool _holds(HoldSummary hold, _RouteRow route) =>
      !hold.wholeAgent &&
      hold.handler == route.handler &&
      hold.model == route.model &&
      hold.pool == route.pool;

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    if (_loading) return const Center(child: CircularProgressIndicator());
    return ListView(
      padding: const EdgeInsets.fromLTRB(24, 8, 24, 24),
      children: [
        if (_error != null)
          Text(_error!, style: TextStyle(color: tokens.muted))
        else if (_routes.isEmpty)
          Text(
            'No route is recorded for this Agent: it reaches its model through '
            'its handler alone.',
            style: TextStyle(color: tokens.muted),
          ),
        if (_poolsNote != null)
          Padding(
            padding: const EdgeInsets.only(bottom: 8),
            child: Text(_poolsNote!, style: TextStyle(color: tokens.muted)),
          ),
        for (var at = 0; at < _routes.length; at++)
          _routeCard(context, at, _routes[at]),
        if (!_assistant)
          for (final (operation, agent) in widget.reads)
            for (final hold in agent.holds)
              if (hold.wholeAgent)
                ListTile(
                  key: ValueKey('whole-hold-$operation'),
                  leading: Icon(
                    Icons.pause_circle_outline,
                    color: tokens.danger,
                  ),
                  title: Text(hold.label),
                  subtitle: Text(
                    'Every route of ${agent.agent} is out of use in '
                    '${OperationNames.of(operation)}.',
                  ),
                ),
      ],
    );
  }

  Widget _routeCard(BuildContext context, int at, _RouteRow route) {
    final tokens = OoTokens.of(context);
    final agent = _agentIn(route.operation);
    final holds = [
      if (agent != null)
        for (final hold in agent.holds)
          if (_holds(hold, route)) hold,
    ];
    final accounts = [
      if (route.pool != null)
        for (final account in _pools[route.operation] ?? const [])
          if (account.pool == route.pool) account,
    ];
    return Card(
      key: ValueKey('route-$at'),
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          spacing: 4,
          children: [
            Text(
              [
                route.handler ?? 'default handler',
                route.model ?? "the handler's default model",
                if (route.pool != null) 'pool ${route.pool}',
              ].join(' · '),
              style: Theme.of(context).textTheme.titleSmall,
            ),
            if (route.operation case final operation?)
              Text(
                OperationNames.of(operation),
                style: TextStyle(color: tokens.muted),
              ),
            if (route.pool == null)
              Text(
                'No pool: the handler\'s own login, so no quota is read for it.',
                style: TextStyle(color: tokens.muted),
              )
            else if (accounts.isEmpty)
              Text(
                'No account of pool ${route.pool} is shown to this account.',
                style: TextStyle(color: tokens.muted),
              ),
            for (final account in accounts)
              Row(
                key: ValueKey('limit-${account.pool}-${account.account}'),
                children: [
                  Icon(
                    account.limitedUntil == null
                        ? Icons.check_circle_outline
                        : Icons.hourglass_bottom,
                    size: 18,
                    color: account.limitedUntil == null
                        ? tokens.success
                        : tokens.danger,
                  ),
                  const SizedBox(width: 6),
                  Flexible(child: Text(poolAccountLine(account))),
                ],
              ),
            for (final hold in holds)
              Row(
                children: [
                  Icon(
                    Icons.pause_circle_outline,
                    color: tokens.danger,
                    size: 18,
                  ),
                  const SizedBox(width: 6),
                  Flexible(child: Text(hold.label)),
                  if (!widget.board.demo &&
                      widget.board.canConfigureAgentRoles(
                        route.operation ?? '',
                      ) &&
                      !_changing)
                    TextButton(
                      onPressed: () =>
                          unawaited(_lift(route.operation!, agent!, hold)),
                      child: const Text('Lift hold'),
                    ),
                ],
              ),
          ],
        ),
      ),
    );
  }

  Future<void> _lift(
    String operation,
    AgentSummary agent,
    HoldSummary hold,
  ) async {
    setState(() => _changing = true);
    try {
      if (await liftAgentHold(context, widget.board, operation, agent, hold)) {
        await widget.changed();
      }
    } finally {
      if (mounted) setState(() => _changing = false);
    }
  }
}

/// The Agent's scorecard row in each Operation the person may read one in.
class AgentScorecardTab extends StatelessWidget {
  const AgentScorecardTab({
    required this.board,
    required this.agent,
    required this.operations,
    super.key,
  });

  final MissionBoard board;
  final String agent;
  final List<String> operations;

  @override
  Widget build(BuildContext context) {
    final shown = [
      for (final operation in operations)
        if (board.canReadScorecard(operation)) operation,
    ];
    return ListView(
      padding: const EdgeInsets.fromLTRB(24, 8, 24, 24),
      children: [
        if (shown.isEmpty) const Text('No scorecard is open to this account.'),
        for (final operation in shown)
          ScorecardSection(
            key: ValueKey('scorecard-$operation'),
            board: board,
            operation: operation,
            onlyAgent: agent,
          ),
      ],
    );
  }
}

/// The Agent's loadout record: what its Runs are issued, with the MCP servers, secrets and
/// environment it names.
class AgentLoadout extends StatefulWidget {
  const AgentLoadout({required this.board, required this.agent, super.key});

  final MissionBoard board;
  final String agent;

  @override
  State<AgentLoadout> createState() => _AgentLoadoutState();
}

class _AgentLoadoutState extends State<AgentLoadout> {
  late Future<RosterRecord?> _record = _read();

  Future<RosterRecord?> _read() async {
    final records = await widget.board.loadRoster('loadouts');
    return records.records.where((r) => r.key == widget.agent).firstOrNull;
  }

  Future<void> _edit(RosterRecord? record) async {
    final change = await showRecordEditor(
      context,
      board: widget.board,
      kind: 'loadouts',
      recordKey: record?.key,
    );
    if (change != null && mounted) setState(() => _record = _read());
  }

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    return FutureBuilder<RosterRecord?>(
      future: _record,
      builder: (context, snapshot) {
        if (snapshot.hasError) {
          final error = snapshot.error;
          return Padding(
            padding: const EdgeInsets.all(24),
            child: Text(error is StateError ? error.message : '$error'),
          );
        }
        if (snapshot.connectionState != ConnectionState.done) {
          return const Center(child: CircularProgressIndicator());
        }
        final record = snapshot.data;
        return ListView(
          padding: const EdgeInsets.all(24),
          children: [
            Text('LOADOUT', style: ooSectionLabel(context)),
            const SizedBox(height: 8),
            if (record == null)
              Text(
                'No loadout is recorded for ${widget.agent}: its Runs get '
                "the handler's own environment.",
                style: TextStyle(color: tokens.muted),
              )
            else
              DefinitionList(definition: record.definition),
            const SizedBox(height: 16),
            Align(
              alignment: Alignment.centerLeft,
              child: OutlinedButton.icon(
                key: const ValueKey('agent-edit-loadout'),
                onPressed: () => unawaited(_edit(record)),
                icon: const Icon(Icons.tune),
                label: Text(
                  record == null
                      ? 'Add a loadout'
                      : widget.board.canManageRecords('loadouts')
                      ? "Edit ${widget.agent}'s loadout"
                      : "View ${widget.agent}'s loadout",
                ),
              ),
            ),
          ],
        );
      },
    );
  }
}

/// A record's definition, one key per line; nested values as compact JSON.
class DefinitionList extends StatelessWidget {
  const DefinitionList({required this.definition, super.key});

  final Map<String, dynamic> definition;

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      spacing: 4,
      children: [
        if (definition.isEmpty)
          Text('The record is empty.', style: TextStyle(color: tokens.muted)),
        for (final MapEntry(:key, :value) in definition.entries)
          Wrap(
            crossAxisAlignment: WrapCrossAlignment.start,
            spacing: 8,
            children: [
              Text(key, style: TextStyle(color: tokens.muted)),
              Text(value is String ? value : jsonEncode(value)),
            ],
          ),
      ],
    );
  }
}

/// The Missions the Agent ran, each opening its page, and the reviews it is named in.
class AgentMissions extends StatelessWidget {
  const AgentMissions({
    required this.board,
    required this.agent,
    required this.onRoute,
    super.key,
  });

  final MissionBoard board;
  final String agent;
  final ValueChanged<OoRoute> onRoute;

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    final ran = {
      for (final run in board.runs)
        if (run.agent == agent) (run.operationId, run.missionId),
    };
    final missions = [
      for (final mission in board.missionGroups())
        if (ran.contains((mission.operationId, mission.missionId))) mission,
    ];
    return ListView(
      padding: const EdgeInsets.fromLTRB(24, 8, 24, 24),
      children: [
        Wrap(
          spacing: 8,
          children: [
            TextButton(
              key: const ValueKey('agent-all-missions'),
              onPressed: () => onRoute(
                const OoRoute(OoPage.missions).withField('agent', agent),
              ),
              child: const Text('Open in Missions'),
            ),
            TextButton(
              key: const ValueKey('agent-reviews'),
              onPressed: () => onRoute(
                const OoRoute(OoPage.missions)
                    .withField('agent', agent)
                    .withField('reviews', 'show'),
              ),
              child: const Text('Reviews of its work'),
            ),
          ],
        ),
        if (missions.isEmpty)
          Padding(
            padding: const EdgeInsets.only(top: 12),
            child: Text(
              'No Mission of this Agent is on the board.',
              style: TextStyle(color: tokens.muted),
            ),
          ),
        for (final mission in missions)
          ListTile(
            key: ValueKey('agent-mission-${mission.missionId}'),
            contentPadding: EdgeInsets.zero,
            leading: OoStateMark(mission.state),
            title: Text(board.handleOf(mission.operationId, mission.missionId)),
            subtitle: Text(
              '${OperationNames.of(mission.operationId)} · ${mission.state}',
            ),
            onTap: () => onRoute(
              const OoRoute(OoPage.missions)
                  .withField('operation_id', mission.operationId)
                  .withField('mission_id', mission.missionId),
            ),
          ),
      ],
    );
  }
}

/// The Agent's roster record, and the buttons that open it and its loadout in the editor.
class AgentConfiguration extends StatefulWidget {
  const AgentConfiguration({
    required this.board,
    required this.agent,
    super.key,
  });

  final MissionBoard board;
  final String agent;

  @override
  State<AgentConfiguration> createState() => _AgentConfigurationState();
}

class _AgentConfigurationState extends State<AgentConfiguration> {
  late Future<RosterRecord?> _record = _read();

  Future<RosterRecord?> _read() async {
    final records = await widget.board.loadRoster('agents');
    return records.records.where((r) => r.key == widget.agent).firstOrNull;
  }

  Future<void> _edit() async {
    final change = await showRecordEditor(
      context,
      board: widget.board,
      kind: 'agents',
      recordKey: widget.agent,
    );
    if (change != null && mounted) setState(() => _record = _read());
  }

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    return ListView(
      padding: const EdgeInsets.all(24),
      children: [
        Text('CONFIGURATION', style: ooSectionLabel(context)),
        const SizedBox(height: 8),
        FutureBuilder<RosterRecord?>(
          future: _record,
          builder: (context, snapshot) => switch (snapshot) {
            AsyncSnapshot(hasError: true) => Text(
              snapshot.error is StateError
                  ? (snapshot.error! as StateError).message
                  : '${snapshot.error}',
            ),
            AsyncSnapshot(connectionState: ConnectionState.done, data: null) =>
              Text(
                'No roster record names ${widget.agent}.',
                style: TextStyle(color: tokens.muted),
              ),
            AsyncSnapshot(data: final record?) => DefinitionList(
              definition: record.definition,
            ),
            _ => const LinearProgressIndicator(),
          },
        ),
        const SizedBox(height: 16),
        Align(
          alignment: Alignment.centerLeft,
          child: OutlinedButton.icon(
            key: const ValueKey('agent-edit-record'),
            onPressed: () => unawaited(_edit()),
            icon: const Icon(Icons.tune),
            label: Text(
              widget.board.canManageRoster
                  ? "Edit ${widget.agent}'s record"
                  : "View ${widget.agent}'s record",
            ),
          ),
        ),
      ],
    );
  }
}
