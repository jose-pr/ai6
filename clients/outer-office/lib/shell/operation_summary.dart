import 'package:material_ui/material_ui.dart';

import '../access/access_words.dart';
import 'oo_link.dart';
import '../main.dart';
import '../routes/oo_route.dart';
import '../theme/oo_icon.dart';
import '../theme/oo_theme.dart';
import '../timeline/timeline_page.dart';
import 'oo_freshness.dart';
import 'oo_shell.dart';
import 'overview_page.dart' show timelineKindIcon;

/// One Operation at a glance: what the person may do there, its Missions counted by state
/// (each count a link to the Missions with that state), the held briefs and Mission proposals
/// waiting, and its newest activity.
///
/// Only what the board and the Operation's timeline already hold: the share of Missions done,
/// no forecast and no health score.
class OperationSummary extends StatefulWidget {
  const OperationSummary({
    required this.board,
    required this.operation,
    required this.pages,
    required this.onRoute,
    super.key,
  });

  final MissionBoard board;
  final UserOperationAccess operation;

  /// The pages this person may open; a link goes only to one of these.
  final List<OoPage> pages;
  final ValueChanged<OoRoute> onRoute;

  @override
  State<OperationSummary> createState() => _OperationSummaryState();
}

class _OperationSummaryState extends State<OperationSummary> {
  late Future<TimelinePageSummary>? _timeline = _load();

  String get _id => widget.operation.operationId;

  /// What the Stations report as looser than the default for this Operation.
  List<String> _issuesWeakened(MissionBoard board) {
    final marker = 'Operation "$_id" issues is weakened: ';
    return {
      for (final station in board.stationBoard.stations)
        for (final line in station.issuesWeakened)
          if (line.startsWith(marker)) line.substring(marker.length),
    }.toList(growable: false);
  }

  /// The newest items of its timeline, only for a person who may read it.
  Future<TimelinePageSummary>? _load() =>
      widget.board.timelineOperations.contains(_id)
      ? widget.board.loadTimeline(
          operationId: _id,
          limit: widget.board.limits.pages.summary,
        )
      : null;

  @override
  void didUpdateWidget(OperationSummary oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.operation.operationId != _id) _timeline = _load();
  }

  OoRoute _missions([List<String> states = const []]) =>
      OoRoute(OoPage.missions)
          .withField('operation_id', _id)
          .withField('state', states);

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    final text = Theme.of(context).textTheme;
    final board = widget.board;
    final counts = <String, int>{};
    for (final mission in board.missionGroups()) {
      if (mission.operationId != _id) continue;
      counts.update(mission.state, (count) => count + 1, ifAbsent: () => 1);
    }
    final total = counts.values.fold(0, (sum, count) => sum + count);
    final done = counts['done'] ?? 0;
    final canWatchBriefs =
        board.proposalOperations.contains(_id) &&
        widget.pages.contains(OoPage.briefings);
    final held = board.heldBriefs.where((b) => b.operationId == _id).length;
    final proposals = board.missionProposals
        .where((proposal) => proposal.operationId == _id)
        .length;
    final briefings = OoRoute(OoPage.briefings);
    return ListView(
      padding: const EdgeInsets.all(24),
      children: [
        Text('YOUR ACCESS', style: ooSectionLabel(context)),
        const SizedBox(height: 6),
        OoAccessSummary(widget.operation.actions),
        if (_issuesWeakened(board) case final weakened
            when weakened.isNotEmpty) ...[
          const SizedBox(height: 20),
          Text(
            'ISSUE SETTINGS LOOSER THAN THE DEFAULT',
            style: ooSectionLabel(context),
          ),
          const SizedBox(height: 6),
          for (final line in weakened)
            Text(line, style: text.bodySmall?.copyWith(color: tokens.warning)),
        ],
        const SizedBox(height: 20),
        Text('MISSIONS', style: ooSectionLabel(context)),
        const SizedBox(height: 6),
        if (total == 0)
          Text(
            'No Missions of this Operation are on the board.',
            style: TextStyle(color: tokens.muted),
          )
        else ...[
          Text(
            '$done of $total ${total == 1 ? 'Mission' : 'Missions'} done',
            style: text.bodyMedium,
          ),
          const SizedBox(height: 6),
          LinearProgressIndicator(value: done / total),
          const SizedBox(height: 10),
          Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [
              for (final state in boardStates)
                if (counts[state] case final count?)
                  ActionChip(
                    key: ValueKey('count-$state'),
                    avatar: OoStateMark(state),
                    label: Text('$state $count'),
                    tooltip: 'Show the $state Missions of $_id',
                    onPressed: () => widget.onRoute(_missions([state])),
                  ),
            ],
          ),
        ],
        const SizedBox(height: 20),
        Text('KNOWLEDGE', style: ooSectionLabel(context)),
        Align(
          alignment: Alignment.centerLeft,
          child: TextButton.icon(
            key: const ValueKey('operation-memory'),
            onPressed: () => widget.onRoute(
              OoRoute(OoPage.reports)
                  .withField('operation', [_id])
                  .withField('report_kind', ['memory']),
            ),
            icon: const Icon(Icons.menu_book_outlined),
            label: Text("$_id's memory"),
          ),
        ),
        if (widget.pages.contains(OoPage.sleepers) ||
            widget.pages.contains(OoPage.greenInk)) ...[
          const SizedBox(height: 20),
          Text('AUTOMATION AND WAITING', style: ooSectionLabel(context)),
          Wrap(
            spacing: 8,
            children: [
              if (widget.pages.contains(OoPage.sleepers) &&
                  board.sleeperOperations.contains(_id))
                TextButton.icon(
                  key: const ValueKey('operation-sleepers'),
                  onPressed: () => widget.onRoute(
                    OoRoute(OoPage.sleepers).withField('operation_id', _id),
                  ),
                  icon: const Icon(Icons.schedule, size: 18),
                  label: const Text('Sleepers'),
                ),
              if (widget.pages.contains(OoPage.greenInk) &&
                  board.greenInkInboxOperations.contains(_id))
                TextButton.icon(
                  key: const ValueKey('operation-green-ink'),
                  onPressed: () => widget.onRoute(
                    OoRoute(OoPage.greenInk).withField('operation_id', _id),
                  ),
                  icon: const Icon(Icons.edit_note, size: 18),
                  label: const Text('Green ink'),
                ),
            ],
          ),
        ],
        if (canWatchBriefs) ...[
          const SizedBox(height: 20),
          Text('WAITING', style: ooSectionLabel(context)),
          Wrap(
            spacing: 8,
            children: [
              TextButton(
                onPressed: () => widget.onRoute(
                  briefings
                      .withField('tab', 'held')
                      .withField('operation_id', _id),
                ),
                child: Text('$held held ${held == 1 ? 'brief' : 'briefs'}'),
              ),
              TextButton(
                onPressed: () => widget.onRoute(
                  briefings
                      .withField('tab', 'proposals')
                      .withField('operation_id', _id),
                ),
                child: Text(
                  '$proposals Mission '
                  '${proposals == 1 ? 'proposal' : 'proposals'}',
                ),
              ),
            ],
          ),
        ],
        if (_timeline case final timeline?) ...[
          const SizedBox(height: 20),
          Row(
            children: [
              Expanded(
                child: Text('RECENT ACTIVITY', style: ooSectionLabel(context)),
              ),
              if (widget.pages.contains(OoPage.timeline))
                TextButton(
                  onPressed: () => widget.onRoute(
                    OoRoute(OoPage.timeline).withField('operation_id', _id),
                  ),
                  child: const Text('View all'),
                ),
            ],
          ),
          FutureBuilder<TimelinePageSummary>(
            future: timeline,
            builder: (context, snapshot) {
              if (snapshot.hasError) {
                return Text(
                  'Recent activity could not be loaded.',
                  style: TextStyle(color: tokens.muted),
                );
              }
              final items = snapshot.data?.items;
              if (items == null) return const LinearProgressIndicator();
              if (items.isEmpty) {
                return Text(
                  'No activity recorded yet.',
                  style: TextStyle(color: tokens.muted),
                );
              }
              return Column(
                children: [
                  for (final item in items.take(
                    widget.board.limits.pages.summary,
                  ))
                    ListTile(
                      dense: true,
                      contentPadding: EdgeInsets.zero,
                      leading: OoDuotone(timelineKindIcon(item.kind), size: 26),
                      title: Text(timelineSentence(item.action)),
                      subtitle: OoLinkLine(item.names),
                      trailing: OoTime(item.at),
                    ),
                ],
              );
            },
          ),
        ],
      ],
    );
  }
}
