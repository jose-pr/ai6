import 'dart:async';
import 'dart:convert';

import 'package:material_ui/material_ui.dart';

import '../main.dart';
import '../routes/oo_filters.dart';
import '../routes/oo_route.dart';
import '../theme/oo_icon.dart';
import '../theme/oo_tokens.dart';
import 'mission_detail.dart';
import 'missions_board.dart';
import 'missions_search.dart';
import 'missions_table.dart';
import '../widgets/oo_data_table.dart' show OoTablePreferences;
import 'oo_empty.dart';
import 'oo_freshness.dart';
import 'oo_shell.dart';
import 'operation_names.dart';

/// The Mission queue: the Missions a Missions route selects, newest update first unless the
/// route sorts, each row saying its state, where it runs and when the board last heard of it.
///
/// A route naming `mission_id` opens that Mission's detail beside the queue where the page is
/// wide enough, and in place of it below that; closing it returns focus to the row that
/// opened it. Briefs vetting holds and Mission proposals are not Missions: when the queue
/// shows queued Missions, a strip counts them and links to Briefings.
class MissionsPage extends StatefulWidget {
  const MissionsPage({
    required this.board,
    required this.route,
    required this.onRoute,
    required this.desktopWindows,
    required this.pages,
    this.onDraftMission,
    super.key,
  });

  /// Asks Moneypenny to draft a Mission in an Operation, the second way in beside the New
  /// Mission page; without her there is no such button.
  final ValueChanged<String>? onDraftMission;

  final MissionBoard board;
  final OoRoute route;
  final ValueChanged<OoRoute> onRoute;
  final bool desktopWindows;

  /// The pages this person may open.
  final List<OoPage> pages;

  @override
  State<MissionsPage> createState() => _MissionsPageState();
}

class _MissionsPageState extends State<MissionsPage> {
  RunSummary? _selectedWebRun;

  /// The route's Mission IDs the gateway was asked about because no Mission on the board goes
  /// by them, each with what it answered: a handle a Mission had before a rename still opens it.
  final _asked = <String, String?>{};
  final _resolved = <String>{};

  /// Asks the gateway which Mission [id] names, then opens it by its UID.
  Future<void> _lookUp(String id) async {
    final found = await board.resolveMission(route['operation_id'], id);
    if (!mounted) return;
    setState(() {
      _asked[id] = found;
      _resolved.add(id);
    });
    if (found != null && found != id && route['mission_id'] == id) {
      widget.onRoute(route.withField('mission_id', found));
    }
  }

  Future<MissionGroup?>? _filedMission;

  /// The Missions the route's compartment covers, as (Operation, Mission), once read.
  Set<(String, String)>? _inCompartment;

  /// Asks the gateway what the route's compartment covers, which only it can say.
  Future<void> _readCompartment() async {
    final compartment = route['compartment'];
    if (compartment == null) {
      setState(() => _inCompartment = null);
      return;
    }
    final response = await board.accessRequest(
      'GET',
      '/v1/missions?compartment=${Uri.encodeQueryComponent(compartment)}',
    );
    if (!mounted || route['compartment'] != compartment) return;
    final listed = response.statusCode == 200
        ? jsonDecode(response.body) as List<dynamic>
        : const <dynamic>[];
    setState(
      () => _inCompartment = {
        for (final mission in listed.cast<Map<String, dynamic>>())
          (mission['operation_id'] as String, mission['mission_id'] as String),
      },
    );
  }

  @override
  void initState() {
    super.initState();
    unawaited(OoTablePreferences.load());
    if (route['compartment'] != null) unawaited(_readCompartment());
  }

  /// The "Mission details" button of each row, by (Operation, Mission).
  final _focus = <(String, String), FocusNode>{};

  MissionBoard get board => widget.board;
  OoRoute get route => widget.route;

  FocusNode _nodeFor(String operationId, String missionId) =>
      _focus.putIfAbsent((operationId, missionId), FocusNode.new);

  @override
  void didUpdateWidget(MissionsPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.board != board ||
        oldWidget.route['operation_id'] != route['operation_id'] ||
        oldWidget.route['mission_id'] != route['mission_id']) {
      _filedMission = null;
    }
    if (oldWidget.route['compartment'] != route['compartment']) {
      unawaited(_readCompartment());
    }
    final was = oldWidget.route['mission_id'];
    if (was != null && route['mission_id'] == null) {
      final node = _focus[(oldWidget.route['operation_id']!, was)];
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) node?.requestFocus();
      });
    }
  }

  @override
  void dispose() {
    for (final node in _focus.values) {
      node.dispose();
    }
    super.dispose();
  }

  void _details(MissionGroup mission) => widget.onRoute(
    route
        .withField('operation_id', mission.operationId)
        .withField('mission_id', mission.missionId),
  );

  void _openRun(BuildContext context, RunSummary run) {
    if (widget.desktopWindows) {
      openRunWindow(context, run, board);
    } else {
      openRunPage(context, run, board);
    }
  }

  // Sized by the width the page has, not the window's: a docked chat takes part of it.
  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, constraints) => _page(context, constraints.maxWidth),
  );

  Widget _page(BuildContext context, double width) {
    final missionId = route['mission_id'];
    // The page's width beside the labelled rail at the wide breakpoint.
    final beside = width >= OoBreakpoints.wide - OoRail.width - 1;
    final showRunPane = !widget.desktopWindows && beside;
    final listRoute = route.without('mission_id').without('tab');
    final selected = missionId == null
        ? null
        : routeMissions(board, route).firstOrNull;
    final queue = _queue(context, listRoute, showRunPane, selected);
    Widget missionDetail(MissionGroup selected) => MissionDetail(
      key: ValueKey((selected.operationId, selected.missionId)),
      board: board,
      mission: selected,
      route: route,
      pages: widget.pages,
      onRoute: widget.onRoute,
      onOpenRun: (run) => _openRun(context, run),
      onClose: () => widget.onRoute(listRoute),
    );
    if (missionId != null &&
        selected == null &&
        !_resolved.contains(missionId)) {
      if (!_asked.containsKey(missionId)) {
        _asked[missionId] = null;
        unawaited(_lookUp(missionId));
      }
      return EmptyFilter(text: 'Looking for Mission $missionId…');
    }
    final operation = route['operation_id'];
    final detail = selected != null
        ? missionDetail(selected)
        : missionId != null && operation != null
        ? FutureBuilder<MissionGroup?>(
            key: ValueKey((operation, missionId)),
            future: _filedMission ??= board.findMission(
              operation,
              _asked[missionId] ?? missionId,
            ),
            builder: (context, read) {
              if (read.connectionState != ConnectionState.done) {
                return EmptyFilter(text: 'Looking for Mission $missionId…');
              }
              if (read.hasError) {
                return Center(
                  child: TextButton(
                    onPressed: () => setState(() => _filedMission = null),
                    child: Text('Could not read Mission $missionId. Try again'),
                  ),
                );
              }
              if (read.data case final mission?) return missionDetail(mission);
              return EmptyFilter(
                text:
                    'Mission $missionId of Operation ${OperationNames.of(operation)} was not found.',
              );
            },
          )
        : null;
    if (!beside) return detail ?? queue;
    final run = _selectedWebRun;
    final pane = run != null && showRunPane
        ? RunDetailPane(
            key: ValueKey(run.runId),
            run: run,
            board: board,
            onClose: () => setState(() => _selectedWebRun = null),
          )
        : detail;
    if (pane == null) return queue;
    return Row(
      children: [
        Expanded(child: queue),
        const VerticalDivider(width: 1),
        SizedBox(width: 440, child: pane),
      ],
    );
  }

  /// The Operations the person may start a Mission in, when they may open the page for it.
  List<String> get _creatable =>
      board.demo || !widget.pages.contains(OoPage.newMission)
      ? const []
      : [
          for (final operation
              in board.userSession?.operations ?? const <UserOperationAccess>[])
            if (board.canCreateMission(operation.operationId))
              operation.operationId,
        ];

  void _openNewMission(String operation) => widget.onRoute(
    const OoRoute(OoPage.newMission).withField('operation_id', operation),
  );

  Widget _queue(
    BuildContext context,
    OoRoute listRoute,
    bool showRunPane,
    MissionGroup? open,
  ) {
    final inCompartment = listRoute['compartment'] == null
        ? null
        : _inCompartment ?? const <(String, String)>{};
    final missions = [
      for (final mission in routeMissions(board, listRoute))
        if (inCompartment == null ||
            inCompartment.contains((mission.operationId, mission.missionId)))
          mission,
    ];
    final waiting = _alsoWaiting(context, listRoute);
    Widget boardViewFor(bool table) => CustomScrollView(
      slivers: [
        SliverToBoxAdapter(
          child: BoardHeader(
            missions: board.missionGroups(),
            selectedStates: listRoute.states,
            onSelectStates: (states) =>
                widget.onRoute(listRoute.withField('state', states)),
            sort: OoSortMenu(
              route: listRoute,
              onRoute: widget.onRoute,
              defaultLabel: 'Last updated, newest first',
            ),
          ),
        ),
        SliverToBoxAdapter(
          child: OoFilterBar(route: listRoute, onRoute: widget.onRoute),
        ),
        if (!board.demo && listRoute['compartment'] == null)
          SliverToBoxAdapter(
            child: MissionsSearch(
              board: board,
              route: listRoute,
              onRoute: widget.onRoute,
            ),
          ),
        if (_creatable.isNotEmpty && missions.isNotEmpty)
          SliverToBoxAdapter(
            child: Padding(
              padding: const EdgeInsets.fromLTRB(24, 0, 24, 4),
              child: Align(
                alignment: Alignment.centerLeft,
                child: FilledButton.icon(
                  key: const ValueKey('missions-new'),
                  icon: const Icon(Icons.add, size: 18),
                  label: const Text('New Mission'),
                  onPressed: () => _openNewMission(
                    _creatable.contains(listRoute['operation_id'])
                        ? listRoute['operation_id']!
                        : _creatable.first,
                  ),
                ),
              ),
            ),
          ),
        if (MediaQuery.sizeOf(context).width >= OoBreakpoints.compact)
          SliverToBoxAdapter(
            child: Padding(
              padding: const EdgeInsets.fromLTRB(24, 0, 24, 4),
              child: Align(
                alignment: Alignment.centerLeft,
                child: ValueListenableBuilder<bool>(
                  valueListenable: OoTablePreferences.missionsAsTable,
                  builder: (context, asTable, _) => SegmentedButton<bool>(
                    key: const ValueKey('missions-view'),
                    showSelectedIcon: false,
                    style: const ButtonStyle(
                      visualDensity: VisualDensity.compact,
                    ),
                    segments: const [
                      ButtonSegment(value: false, label: Text('Cards')),
                      ButtonSegment(value: true, label: Text('Table')),
                    ],
                    selected: {asTable},
                    onSelectionChanged: (chosen) => unawaited(
                      OoTablePreferences.chooseMissionsView(
                        table: chosen.first,
                      ),
                    ),
                  ),
                ),
              ),
            ),
          ),
        if (waiting != null) SliverToBoxAdapter(child: waiting),
        if (board.demo) const SliverToBoxAdapter(child: DemoBanner()),
        if (board.error != null)
          SliverToBoxAdapter(
            child: ErrorBanner(
              apiOrigin: board.apiOrigin,
              onRetry: board.refresh,
            ),
          ),
        if (board.loading && board.runs.isEmpty)
          const SliverFillRemaining(
            hasScrollBody: false,
            child: Center(child: CircularProgressIndicator()),
          )
        else if (missions.isEmpty &&
            boardProblem(board, BoardSource.board) != null)
          SliverFillRemaining(child: boardProblem(board, BoardSource.board))
        else if (missions.isEmpty && listRoute.filtered)
          const SliverFillRemaining(
            hasScrollBody: false,
            child: EmptyFilter(text: 'No Missions match these filters.'),
          )
        else if (missions.isEmpty && board.error == null)
          SliverFillRemaining(
            child: EmptyBoard(
              operations: board.demo
                  ? const []
                  : [
                      for (final operation
                          in board.userSession?.operations ??
                              const <UserOperationAccess>[])
                        if (board.canCreateMission(operation.operationId))
                          operation.operationId,
                    ],
              onCreate: _openNewMission,
              onDraft: widget.onDraftMission,
              operation: listRoute['operation_id'],
            ),
          )
        else if (missions.isEmpty && board.error != null)
          SliverFillRemaining(
            child: OoEmptyState(
              icon: OoIconName.missions,
              title: 'Missions could not be read.',
              body: 'Universal Exports did not answer. The app keeps trying.',
              action: ('Try again', () => board.refresh()),
            ),
          )
        else if (table)
          SliverFillRemaining(
            child: MissionsTable(
              board: board,
              missions: missions,
              route: listRoute,
              onRoute: widget.onRoute,
              onDetails: _details,
              open: open,
            ),
          )
        else
          SliverPadding(
            padding: const EdgeInsets.fromLTRB(24, 8, 24, 36),
            sliver: SliverList.separated(
              itemCount: missions.length,
              separatorBuilder: (_, _) => const SizedBox(height: 12),
              itemBuilder: (context, index) {
                final mission = missions[index];
                return MissionCard(
                  mission: mission,
                  board: board,
                  desktopWindows: widget.desktopWindows,
                  selected:
                      open != null &&
                      open.operationId == mission.operationId &&
                      open.missionId == mission.missionId,
                  detailsFocus: _nodeFor(
                    mission.operationId,
                    mission.missionId,
                  ),
                  onDetails: () => _details(mission),
                  onSelectRun: showRunPane
                      ? (run) => setState(() => _selectedWebRun = run)
                      : null,
                );
              },
            ),
          ),
      ],
    );
    // A wide queue may be a table; the cards show each Mission's Runs, so they stay the
    // default, and a narrow queue always has them.
    return LayoutBuilder(
      builder: (context, box) => ValueListenableBuilder<bool>(
        valueListenable: OoTablePreferences.missionsAsTable,
        builder: (context, asTable, _) =>
            boardViewFor(asTable && box.maxWidth >= OoBreakpoints.compact),
      ),
    );
  }

  /// "Also waiting: N held briefs · N Mission proposals" with a link to each, when the queue
  /// shows queued Missions and either is not zero; `null` otherwise.
  Widget? _alsoWaiting(BuildContext context, OoRoute listRoute) {
    if (!listRoute.states.contains('queued')) return null;
    final operation = listRoute['operation_id'];
    final held = board.heldBriefs
        .where((brief) => operation == null || brief.operationId == operation)
        .length;
    final proposals = board.missionProposals
        .where(
          (proposal) => operation == null || proposal.operationId == operation,
        )
        .length;
    if (held == 0 && proposals == 0) return null;
    final briefings = OoRoute(OoPage.briefings);
    OoRoute link(String tab) => operation == null
        ? briefings.withField('tab', tab)
        : briefings.withField('tab', tab).withField('operation_id', operation);
    final canOpen = widget.pages.contains(OoPage.briefings);
    return Padding(
      padding: const EdgeInsets.fromLTRB(24, 0, 24, 8),
      child: Wrap(
        crossAxisAlignment: WrapCrossAlignment.center,
        spacing: 8,
        children: [
          Text(
            'Also waiting:',
            style: Theme.of(context).textTheme.bodyMedium
                ?.copyWith(color: OoTokens.of(context).muted),
          ),
          TextButton(
            onPressed: canOpen ? () => widget.onRoute(link('held')) : null,
            child: Text('$held held ${held == 1 ? 'brief' : 'briefs'}'),
          ),
          const Text('·'),
          TextButton(
            onPressed: canOpen ? () => widget.onRoute(link('proposals')) : null,
            child: Text(
              '$proposals Mission ${proposals == 1 ? 'proposal' : 'proposals'}',
            ),
          ),
        ],
      ),
    );
  }
}
