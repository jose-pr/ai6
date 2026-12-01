import '../shell/operation_names.dart';

import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../main.dart';
import '../shell/oo_link.dart';
import 'agents_page.dart';

/// What the scorecard calls a run's outcome, in the order a row lists them, with the words
/// a person reads. The first five are the Agent's own and are judged; the rest are shown and
/// not held against it.
const scorecardJudgments = <(String, String)>[
  ('done', 'done'),
  ('failed', 'failed'),
  ('blown', 'blown'),
  ('stalled', 'stalled'),
  ('disputed', 'disputed'),
  ('waiting_on_person', 'waiting on a person'),
  ('budget_stop', 'budget stops'),
  ('parked', 'parked by a limit'),
  ('lost', 'lost with a Station'),
  ('handed_off', 'handed to another'),
  ('withdrawn', 'withdrawn by a person'),
  ('running', 'running'),
  ('unrecorded', 'no outcome recorded'),
];

/// One run behind a number.
@immutable
class ScorecardRun {
  const ScorecardRun({required this.missionId, required this.runId});

  final String missionId;
  final String runId;

  factory ScorecardRun.fromJson(Map<String, dynamic> json) => ScorecardRun(
    missionId: json['mission_id'] as String,
    runId: json['run_id'] as String,
  );
}

/// What a group of runs came to.
@immutable
class ScorecardStanding {
  const ScorecardStanding({
    this.runs = const {},
    this.judged = 0,
    this.failureRate,
    this.smallSample = true,
    this.refusedTools = 0,
    this.tokens = 0,
    this.costMicroUsd = 0,
    this.wallSecs = 0,
  });

  /// The runs of each judgment, by its wire name.
  final Map<String, List<ScorecardRun>> runs;
  final int judged;
  final double? failureRate;

  /// Too few judged runs to rank on.
  final bool smallSample;
  final int refusedTools;
  final int tokens;
  final int costMicroUsd;
  final double wallSecs;

  factory ScorecardStanding.fromJson(Map<String, dynamic> json) {
    final usage = json['usage'] as Map<String, dynamic>? ?? const {};
    return ScorecardStanding(
      runs: {
        for (final entry
            in (json['runs'] as Map<String, dynamic>? ?? const {}).entries)
          entry.key: [
            for (final attempt in entry.value as List<dynamic>)
              ScorecardRun.fromJson(attempt as Map<String, dynamic>),
          ],
      },
      judged: json['judged'] as int? ?? 0,
      failureRate: (json['failure_rate'] as num?)?.toDouble(),
      smallSample: json['small_sample'] as bool? ?? true,
      refusedTools: json['refused_tools'] as int? ?? 0,
      tokens: (usage['input'] as int? ?? 0) + (usage['output'] as int? ?? 0),
      costMicroUsd: usage['cost_micro_usd'] as int? ?? 0,
      wallSecs: (json['wall_secs'] as num?)?.toDouble() ?? 0,
    );
  }

  int count(String judgment) => runs[judgment]?.length ?? 0;

  /// `3 of 4 judged · 25 % failed`, or what stands in its place with nothing judged.
  String get summary {
    if (judged == 0) return 'nothing judged yet';
    final rate = failureRate;
    return [
      '$judged judged',
      if (rate != null) '${(rate * 100).round()} % failed',
      if (smallSample) 'small sample: not ranked',
    ].join(' · ');
  }

  /// `$1.23 · 4,500 tokens · 12 min`.
  String get spend => [
    '\$${(costMicroUsd / 1e6).toStringAsFixed(2)}',
    '$tokens tokens',
    if (refusedTools > 0) '$refusedTools tools refused',
    '${(wallSecs / 60).round()} min',
  ].join(' · ');
}

/// One row of the scorecard: a name and what its runs came to.
@immutable
class ScorecardRow {
  const ScorecardRow({
    required this.title,
    required this.standing,
    this.children = const [],
  });

  final String title;
  final ScorecardStanding standing;
  final List<ScorecardRow> children;
}

/// One trial shown alongside its own grade and reported spend.
@immutable
class ScorecardTrial {
  const ScorecardTrial(this.mission, this.agent, this.name, this.detail);

  final String mission;
  final String? agent;
  final String name;
  final String detail;

  factory ScorecardTrial.fromJson(Map<String, dynamic> json) {
    final trial = json['trial'] as Map<String, dynamic>;
    final route = trial['route'] as Map<String, dynamic>;
    final usage = json['usage'] as Map<String, dynamic>;
    final seconds = json['wall_seconds'] as num?;
    final grade = switch (json['passed']) {
      true => 'Pass',
      false => 'Fail',
      _ => 'Ungraded',
    };
    final cost = (usage['cost_micro_usd'] as num? ?? 0) / 1e6;
    return ScorecardTrial(
      json['mission_id'] as String,
      json['agent'] as String?,
      '${trial['suite'] ?? 'Replay'} · ${trial['case']}',
      [
        grade,
        '${trial['role']}',
        '${route['model'] ?? route['handler']}',
        '\$${cost.toStringAsFixed(6)} reported',
        if (seconds != null) '${seconds.round()} s',
        if (trial['commit'] == null) 'Original starting commit unavailable',
      ].join(' · '),
    );
  }
}

/// An Operation's scorecard.
@immutable
class ScorecardSummary {
  const ScorecardSummary({
    required this.windowDays,
    required this.smallSample,
    required this.agents,
    required this.models,
    this.unattributed = 0,
    this.trials = const [],
  });

  final int windowDays;
  final int smallSample;
  final List<ScorecardRow> agents;
  final List<ScorecardRow> models;
  final List<ScorecardTrial> trials;

  /// Runs whose record names no Agent.
  final int unattributed;

  factory ScorecardSummary.fromJson(Map<String, dynamic> json) {
    String model(Object? name) => name == null ? 'default model' : '$name';
    return ScorecardSummary(
      windowDays: json['window_days'] as int? ?? 0,
      smallSample: json['small_sample'] as int? ?? 0,
      unattributed: json['unattributed'] as int? ?? 0,
      agents: [
        for (final agent in json['agents'] as List<dynamic>? ?? const [])
          ScorecardRow(
            title: (agent as Map<String, dynamic>)['agent'] as String,
            standing: ScorecardStanding.fromJson(
              agent['standing'] as Map<String, dynamic>,
            ),
            children: [
              for (final route in agent['routes'] as List<dynamic>)
                ScorecardRow(
                  title: [
                    (route as Map<String, dynamic>)['route']['handler'],
                    model(route['route']['model']),
                    if (route['route']['pool'] case final pool?) 'pool $pool',
                  ].join(' · '),
                  standing: ScorecardStanding.fromJson(
                    route['standing'] as Map<String, dynamic>,
                  ),
                ),
            ],
          ),
      ],
      models: [
        for (final entry in json['models'] as List<dynamic>? ?? const [])
          ScorecardRow(
            title: model((entry as Map<String, dynamic>)['model']),
            standing: ScorecardStanding.fromJson(
              entry['standing'] as Map<String, dynamic>,
            ),
          ),
      ],
      trials: [
        for (final row in json['trials'] as List<dynamic>? ?? const [])
          ScorecardTrial.fromJson(row as Map<String, dynamic>),
      ],
    );
  }

  String get window =>
      windowDays == 0 ? 'every run on record' : 'the last $windowDays days';
}

/// The scorecards of [operations] under one collapsed heading, so the table below keeps the
/// page. Opened, they scroll within a bounded height; each names the Operation it is for.
class ScorecardsArea extends StatelessWidget {
  const ScorecardsArea({
    required this.board,
    required this.operations,
    super.key,
  });

  final MissionBoard board;
  final List<String> operations;

  @override
  Widget build(BuildContext context) {
    if (operations.isEmpty) return const SizedBox.shrink();
    return Card(
      child: ExpansionTile(
        title: const Text('Scorecards'),
        subtitle: Text(
          operations.length == 1
              ? operations.single
              : '${operations.length} Operations',
        ),
        children: [
          ConstrainedBox(
            constraints: const BoxConstraints(maxHeight: 280),
            child: ListView(
              shrinkWrap: true,
              children: [
                for (final operation in operations)
                  ScorecardSection(
                    key: ValueKey(operation),
                    board: board,
                    operation: operation,
                  ),
              ],
            ),
          ),
        ],
      ),
    );
  }
}

/// The scorecard of an Operation's Agents, routes and models, with every number opening the
/// Missions behind it.
class ScorecardSection extends StatefulWidget {
  const ScorecardSection({
    required this.board,
    required this.operation,
    this.onlyAgent,
    super.key,
  });

  final MissionBoard board;
  final String operation;

  /// Shows this Agent's row alone, opened, in place of the whole scorecard.
  final String? onlyAgent;

  @override
  State<ScorecardSection> createState() => _ScorecardSectionState();
}

class _ScorecardSectionState extends State<ScorecardSection> {
  ScorecardSummary? _card;
  String? _error;
  bool _forbidden = false;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  @override
  void didUpdateWidget(ScorecardSection oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.operation != widget.operation) {
      setState(() => _card = null);
      unawaited(_load());
    }
  }

  Future<void> _load() async {
    final operation = widget.operation;
    try {
      final card = await widget.board.loadScorecard(operation);
      if (!mounted || operation != widget.operation) return;
      setState(() {
        _card = card;
        _error = null;
      });
    } on ReadForbidden {
      // The account lacks the action here: nothing to show, nothing wrong.
      if (mounted) setState(() => _forbidden = true);
    } on StateError catch (error) {
      if (mounted) setState(() => _error = error.message);
    }
  }

  Future<void> _queue(String agent) async {
    final operation = widget.operation;
    try {
      final suites = await widget.board.loadTrialSuites(operation);
      final agents = await widget.board.loadAgents(operation);
      if (!mounted || operation != widget.operation) return;
      final routes = [
        for (final row in agents)
          if (row.agent == agent)
            for (final route in row.routes)
              if (route.handler != null && route.model != null) route,
      ];
      final choices = [
        for (final suite in suites)
          for (final item in suite['cases'] as List<dynamic>)
            (
              suite['id'] as String,
              item['id'] as String,
              item['title'] as String,
              suite['budget'] as Map<String, dynamic>,
            ),
      ];
      if (choices.isEmpty || routes.isEmpty) {
        throw StateError(
          'A registered suite and a named model route are required.',
        );
      }
      var choice = choices.first;
      AgentRouteSummary route = routes.first;
      final confirmed = await showDialog<bool>(
        context: context,
        builder: (context) => StatefulBuilder(
          builder: (context, update) => AlertDialog(
            title: Text('Queue a trial for $agent'),
            content: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                DropdownButton<(String, String, String, Map<String, dynamic>)>(
                  isExpanded: true,
                  value: choice,
                  items: [
                    for (final value in choices)
                      DropdownMenuItem(
                        value: value,
                        child: Text('${value.$1} · ${value.$3}'),
                      ),
                  ],
                  onChanged: (value) {
                    if (value != null) update(() => choice = value);
                  },
                ),
                DropdownButton<AgentRouteSummary>(
                  isExpanded: true,
                  value: route,
                  items: [
                    for (final value in routes)
                      DropdownMenuItem(
                        value: value,
                        child: Text(
                          [
                            value.handler,
                            value.model,
                            if (value.pool != null) value.pool,
                          ].join(' · '),
                        ),
                      ),
                  ],
                  onChanged: (value) {
                    if (value != null) update(() => route = value);
                  },
                ),
                Text(
                  '${choice.$4['turns']} turns · ${choice.$4['tokens']} tokens · '
                  '\$${((choice.$4['estimate_micro_usd'] as num) / 1e6).toStringAsFixed(6)} estimated',
                ),
              ],
            ),
            actions: [
              TextButton(
                onPressed: () => Navigator.pop(context, false),
                child: const Text('Cancel'),
              ),
              FilledButton(
                onPressed: () => Navigator.pop(context, true),
                child: const Text('Queue trial'),
              ),
            ],
          ),
        ),
      );
      if (confirmed != true || !mounted || operation != widget.operation) {
        return;
      }
      final handle = await widget.board.queueSuiteTrial(
        operation,
        agent,
        route,
        choice.$1,
        choice.$2,
      );
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('Queued $handle')));
      await _load();
    } on StateError catch (error) {
      if (mounted) {
        ScaffoldMessenger.of(context)
            .showSnackBar(SnackBar(content: Text(error.message)));
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    if (_forbidden) return const SizedBox.shrink();
    final card = _card;
    final theme = Theme.of(context);
    final only = widget.onlyAgent;
    final agents = [
      if (card != null)
        for (final row in card.agents)
          if (only == null || row.title == only) row,
    ];
    final trials = [
      if (card != null)
        for (final row in card.trials)
          if (only == null || row.agent == only) row,
    ];
    return Card(
      child: ExpansionTile(
        initiallyExpanded: only != null,
        title: Text('Scorecard · ${OperationNames.of(widget.operation)}'),
        subtitle: Text(
          card == null
              ? (_error ?? 'Reading the Runs…')
              : 'Over ${card.window}. Done, failed, blown, stalled and disputed '
                    'are the Agent\'s own; the rest are shown, not held against it.',
        ),
        childrenPadding: const EdgeInsets.fromLTRB(16, 0, 16, 12),
        expandedCrossAxisAlignment: CrossAxisAlignment.start,
        children: [
          if (card != null) ...[
            for (final row in agents)
              _RowTile(
                row: row,
                operation: widget.operation,
                board: widget.board,
                depth: 0,
              ),
            if (agents.isEmpty)
              Text(
                only == null
                    ? 'No Agent has run a Mission here in this window.'
                    : '$only has run no Mission here in this window.',
              ),
            if (only == null && card.models.isNotEmpty) ...[
              const SizedBox(height: 12),
              Text('By model', style: theme.textTheme.titleSmall),
              for (final row in card.models)
                _RowTile(
                  row: row,
                  operation: widget.operation,
                  board: widget.board,
                  depth: 0,
                ),
            ],
            if (only == null && card.unattributed > 0)
              Text(
                '${card.unattributed} runs name no Agent; they count '
                'toward their model only.',
                style: theme.textTheme.bodySmall,
              ),
            if (trials.isNotEmpty ||
                (only != null &&
                    widget.board.canCreateMission(widget.operation))) ...[
              const SizedBox(height: 12),
              Text('Trials', style: theme.textTheme.titleSmall),
              if (only != null &&
                  widget.board.canCreateMission(widget.operation))
                TextButton(
                  onPressed: () => unawaited(_queue(only)),
                  child: const Text('Queue a trial'),
                ),
              for (final row in trials)
                ListTile(
                  title: Text(row.name),
                  subtitle: Text(row.detail),
                  onTap: OoLinks.opener(
                    context,
                    OoLinkTo.mission(widget.operation, row.mission),
                  ),
                ),
            ],
            Text(
              'A row with fewer than ${card.smallSample} judged runs is a '
              'small sample and ranks nothing. Grades compare within one '
              'trial suite.',
              style: theme.textTheme.bodySmall,
            ),
          ],
        ],
      ),
    );
  }
}

class _RowTile extends StatelessWidget {
  const _RowTile({
    required this.row,
    required this.operation,
    required this.board,
    required this.depth,
  });

  final ScorecardRow row;
  final String operation;
  final MissionBoard board;
  final int depth;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final standing = row.standing;
    return Padding(
      padding: EdgeInsets.only(left: depth * 16.0, top: 6),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(row.title, style: theme.textTheme.titleSmall),
          Text(standing.summary, style: theme.textTheme.bodySmall),
          Wrap(
            spacing: 4,
            children: [
              for (final (name, words) in scorecardJudgments)
                if (standing.count(name) > 0)
                  ActionChip(
                    label: Text('${standing.count(name)} $words'),
                    tooltip: 'Open the Missions behind this number',
                    onPressed: () {
                      // Resolved here: a dialog sits above the page that knows the links.
                      final opened = [
                        for (final attempt in standing.runs[name]!)
                          (
                            board.handleOf(operation, attempt.missionId),
                            OoLinks.opener(
                              context,
                              OoLinkTo.mission(operation, attempt.missionId),
                            ),
                          ),
                      ];
                      unawaited(
                        showDialog<void>(
                          context: context,
                          builder: (_) => _RunsDialog(
                            title: '${row.title}: $words',
                            missions: opened,
                          ),
                        ),
                      );
                    },
                  ),
            ],
          ),
          Text(standing.spend, style: theme.textTheme.bodySmall),
          for (final child in row.children)
            _RowTile(
              row: child,
              operation: operation,
              board: board,
              depth: depth + 1,
            ),
        ],
      ),
    );
  }
}

class _RunsDialog extends StatelessWidget {
  const _RunsDialog({required this.title, required this.missions});

  final String title;

  /// Each Mission behind the number and what opens it; null where this account may not.
  final List<(String, VoidCallback?)> missions;

  @override
  Widget build(BuildContext context) => AlertDialog(
    title: Text(title),
    content: SizedBox(
      width: 360,
      child: ListView(
        shrinkWrap: true,
        children: [
          for (final (mission, open) in missions)
            Align(
              alignment: Alignment.centerLeft,
              child: TextButton(
                onPressed: open == null
                    ? null
                    : () {
                        Navigator.of(context).pop();
                        open();
                      },
                child: Text(mission),
              ),
            ),
        ],
      ),
    ),
    actions: [
      TextButton(
        onPressed: () => Navigator.of(context).pop(),
        child: const Text('Close'),
      ),
    ],
  );
}
