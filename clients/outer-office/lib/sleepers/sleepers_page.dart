import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../main.dart';
import '../routes/oo_filters.dart';
import '../routes/oo_route.dart';
import '../routes/oo_scope.dart';
import '../settings/oo_config.dart';
import '../shell/oo_empty.dart';
import '../shell/oo_freshness.dart';
import '../shell/oo_link.dart';
import '../shell/operation_names.dart';
import '../theme/oo_icon.dart';
import '../theme/oo_tokens.dart';
import '../widgets/oo_data_table.dart';
import 'sleeper_summary.dart';

/// One Sleeper of one Operation, as a row.
typedef SleeperRow = (String operation, SleeperSummary sleeper);

/// The Sleepers, AI6's recurring tasks: what starts each, when it fires next, what its last
/// window did, whether its current definition is authorized, and the verbs for those who hold
/// `mission.control`.
///
/// The [route] (page `sleepers`) names the Operation, or none for All, and may narrow the list
/// to one `sleeper`.
class SleepersPage extends StatefulWidget {
  const SleepersPage({
    required this.board,
    required this.route,
    required this.onRoute,
    this.refreshEvery = RefreshSettings.defaultSlow,
    super.key,
  });

  final MissionBoard board;
  final OoRoute route;
  final ValueChanged<OoRoute> onRoute;

  /// How often the Sleepers are read again while the page is shown.
  final Duration? refreshEvery;

  @override
  State<SleepersPage> createState() => _SleepersPageState();
}

class _SleepersPageState extends State<SleepersPage> {
  List<SleeperRow> _rows = const [];

  /// The Operations whose Sleepers could not be read, with why.
  Map<String, String> _failed = const {};
  bool _loading = false;
  Timer? _timer;

  OoScope get _scope => OoScope(widget.route, widget.board.sleeperOperations);

  String? get _error =>
      _scope.shown.length == 1 ? _failed[_scope.shown.single] : null;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
    if (widget.refreshEvery case final every?) {
      _timer = Timer.periodic(every, (_) {
        if (widget.board.visible) unawaited(_load());
      });
    }
  }

  @override
  void didUpdateWidget(SleepersPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.route['operation_id'] != widget.route['operation_id']) {
      setState(() {
        _rows = const [];
        _failed = const {};
      });
      unawaited(_load());
    }
  }

  @override
  void dispose() {
    _timer?.cancel();
    super.dispose();
  }

  Future<void> _load() async {
    final shown = _scope.shown;
    if (shown.isEmpty) return;
    setState(() => _loading = true);
    final read = await readEach(shown, widget.board.loadSleepers, _rows);
    if (!mounted || shown.join('\n') != _scope.shown.join('\n')) return;
    setState(() {
      _rows = read.rows;
      _failed = read.failed;
      _loading = false;
    });
  }

  /// Whether the person holds `mission.control` in [operation].
  bool _controls(String operation) =>
      widget.board.sleeperControlOperations.contains(operation);

  /// Sends [verb] for the Sleeper and says what the gateway answered, in its words.
  Future<void> _send(
    SleeperRow row,
    String verb, {
    bool supersede = false,
  }) async {
    final messenger = ScaffoldMessenger.of(context);
    String outcome;
    try {
      outcome = await widget.board.sleeperVerb(
        row.$1,
        row.$2.name,
        verb,
        supersede: supersede,
      );
    } on GatewayRefused catch (refused) {
      outcome = refused.message;
    } on Object catch (error) {
      outcome = error is StateError
          ? error.message
          : 'The request could not be sent.';
    }
    messenger.showSnackBar(SnackBar(content: Text(outcome)));
    if (mounted) unawaited(_load());
  }

  Future<bool> _ask(String title, String body, String confirm) async =>
      await showDialog<bool>(
        context: context,
        builder: (context) => AlertDialog(
          title: Text(title),
          content: Text(body),
          actions: [
            TextButton(
              onPressed: () => Navigator.of(context).pop(false),
              child: const Text('Cancel'),
            ),
            FilledButton(
              onPressed: () => Navigator.of(context).pop(true),
              child: Text(confirm),
            ),
          ],
        ),
      ) ??
      false;

  Future<void> _runNow(SleeperRow row) async {
    final sleeper = row.$2;
    final running = sleeper.standing && (sleeper.last?.inFlight ?? false);
    if (!running) return _send(row, 'fire');
    final last = sleeper.last!;
    final supersede = await _ask(
      'Run ${sleeper.name} now?',
      'Its standing Mission ${last.handle} has a Run in flight. Running it now '
          'ends that Run first, as superseded, and starts the next one.',
      'Supersede and run now',
    );
    if (supersede && mounted) await _send(row, 'fire', supersede: true);
  }

  Future<void> _revoke(SleeperRow row) async {
    final confirmed = await _ask(
      'Revoke ${row.$2.name}?',
      'It stops firing until it is authorized again.',
      'Revoke',
    );
    if (confirmed && mounted) await _send(row, 'revoke');
  }

  @override
  Widget build(BuildContext context) {
    final operations = widget.board.sleeperOperations;
    if (operations.isEmpty) {
      return const Center(
        child: Text('No Operation this account may read has Sleepers.'),
      );
    }
    final scope = _scope;
    final shown = scope.shown;
    final named = widget.route['sleeper'];
    final rows = [
      for (final row in _rows)
        if (named == null || row.$2.name == named) row,
    ];
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(24, 16, 24, 8),
          child: Wrap(
            spacing: 16,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: [
              OoOperationPicker(
                scope: scope,
                onRoute: widget.onRoute,
                narrower: const ['sleeper'],
              ),
              IconButton(
                tooltip: 'Refresh Sleepers',
                onPressed: () => unawaited(_load()),
                icon: const Icon(Icons.refresh),
              ),
              OoAddFilter(
                route: widget.route,
                onRoute: widget.onRoute,
                choices: [
                  (
                    field: 'sleeper',
                    values: [for (final (_, sleeper) in _rows) sleeper.name],
                  ),
                ],
              ),
            ],
          ),
        ),
        OoFilterBar(
          route: withoutTableFields(widget.route, const ['trigger']),
          onRoute: widget.onRoute,
        ),
        if (_failed.isNotEmpty && (shown.length > 1 || rows.isNotEmpty))
          OoReadFailures(failed: _failed, several: shown.length > 1),
        Expanded(
          child: scope.unreadable
              ? Center(
                  child: Text(
                    "Operation ${OperationNames.of('${widget.route['operation_id']}')}'s "
                    'Sleepers are not visible to this account.',
                  ),
                )
              : rows.isEmpty && _error != null
              ? OoEmptyState(
                  icon: OoIconName.sleeper,
                  title: _error!,
                  body: 'Nothing is shown because it could not be read.',
                  action: ('Try again', () => unawaited(_load())),
                )
              : rows.isEmpty && _loading
              ? const Center(child: CircularProgressIndicator())
              : rows.isEmpty
              ? OoEmptyState(
                  icon: OoIconName.sleeper,
                  title: named == null
                      ? 'No Sleeper is defined in the Operations shown.'
                      : 'No Sleeper named $named in the Operations shown.',
                  body:
                      'A Sleeper is a recurring task: it starts on a schedule or '
                      'when a source reports an event, and makes a Mission for '
                      'each window. It is written in an Operation record.',
                )
              : OoDataTable<SleeperRow>(
                  rows: rows,
                  rowId: (row) => '${row.$1}/${row.$2.name}',
                  noun: 'Sleepers',
                  route: widget.route,
                  onRoute: widget.onRoute,
                  defaultSort: ('sleeper', true),
                  searchText: (row) =>
                      '${row.$1} ${row.$2.name} ${row.$2.title} '
                      '${row.$2.triggerWords} ${row.$2.authorization}',
                  facets: [
                    OoFacet(
                      id: 'trigger',
                      label: 'Starts',
                      values: (row) => [row.$2.trigger],
                      valueLabel: (value) =>
                          value == 'event' ? 'On an event' : 'On a schedule',
                    ),
                  ],
                  columns: _columns(),
                  cardBuilder: (context, row) => _card(context, row),
                ),
        ),
      ],
    );
  }

  List<OoColumn<SleeperRow>> _columns() => [
    OoColumn(
      id: 'sleeper',
      label: 'Sleeper',
      flex: 3,
      sortKey: (row) => '${row.$2.name}/${row.$1}',
      cell: (context, row) => _name(context, row),
    ),
    OoColumn(
      id: 'starts',
      label: 'Starts',
      flex: 3,
      sortKey: (row) => row.$2.triggerWords,
      cell: (context, row) => _starts(context, row),
    ),
    OoColumn(
      id: 'next',
      label: 'Next window',
      flex: 2,
      sortKey: (row) => row.$2.nextWindow,
      cell: (context, row) => _next(context, row),
    ),
    OoColumn(
      id: 'last',
      label: 'Last result',
      flex: 3,
      sortKey: (row) => row.$2.last?.firedAt,
      cell: (context, row) => _last(context, row),
    ),
    OoColumn(
      id: 'authorization',
      label: 'Authorization',
      flex: 3,
      sortKey: (row) => row.$2.authorization,
      cell: (context, row) => _authorization(context, row),
    ),
  ];

  /// What a narrow screen shows of a row: all of it, one under another.
  Widget _card(BuildContext context, SleeperRow row) => Column(
    crossAxisAlignment: CrossAxisAlignment.start,
    children: [
      _name(context, row),
      const SizedBox(height: 4),
      _starts(context, row),
      const SizedBox(height: 4),
      _next(context, row),
      const SizedBox(height: 4),
      _last(context, row),
      const SizedBox(height: 4),
      _authorization(context, row),
    ],
  );

  Widget _name(BuildContext context, SleeperRow row) {
    final sleeper = row.$2;
    final muted = Theme.of(context).textTheme.bodySmall
        ?.copyWith(color: OoTokens.of(context).muted);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Row(
          children: [
            OoIcon(OoIconName.sleeper),
            const SizedBox(width: 6),
            Flexible(
              child: Text(
                sleeper.name,
                style: Theme.of(context).textTheme.titleSmall,
                overflow: TextOverflow.ellipsis,
              ),
            ),
          ],
        ),
        Text(sleeper.title, style: muted, maxLines: 2),
        OoLinkLine([
          (OperationNames.of(row.$1), OoLinkTo.operation(row.$1)),
          if (sleeper.standing) ('one standing Mission', null),
          if (sleeper.resume) ('resumes', null),
        ]),
      ],
    );
  }

  Widget _starts(BuildContext context, SleeperRow row) {
    final sleeper = row.$2;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(sleeper.triggerWords),
        if (!sleeper.enabled)
          Text(
            'Stopped by an operator',
            style: Theme.of(context).textTheme.bodySmall
                ?.copyWith(color: OoTokens.of(context).warning),
          ),
      ],
    );
  }

  Widget _next(BuildContext context, SleeperRow row) {
    final sleeper = row.$2;
    final style = Theme.of(context).textTheme.bodySmall
        ?.copyWith(color: OoTokens.of(context).muted);
    if (sleeper.trigger == 'event') {
      return Text('When its event comes', style: style);
    }
    if (!sleeper.enabled) return Text('None while stopped', style: style);
    return OoTime(sleeper.nextWindow, style: style);
  }

  Widget _last(BuildContext context, SleeperRow row) {
    final sleeper = row.$2;
    final last = sleeper.last;
    final muted = Theme.of(context).textTheme.bodySmall
        ?.copyWith(color: OoTokens.of(context).muted);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (last == null)
          Text('Nothing has fired yet', style: muted)
        else ...[
          OoLinkLine([
            (
              '${last.handle} · ${last.stateWords}',
              OoLinkTo.mission(row.$1, last.missionId),
            ),
          ]),
          Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              Text('${last.startedWords} ', style: muted),
              OoTime(last.firedAt, style: muted),
            ],
          ),
          if (last.reason case final reason?)
            Text(reason, style: muted, maxLines: 2),
        ],
        if (sleeper.notFired case final why?)
          Text('The latest window has not fired: $why', style: muted),
        if (sleeper.runNowWaiting)
          Text(
            'A run now waits for the Run in flight to be superseded',
            style: muted,
          ),
      ],
    );
  }

  Widget _authorization(BuildContext context, SleeperRow row) {
    final sleeper = row.$2;
    final tokens = OoTokens.of(context);
    final may = _controls(row.$1);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          sleeper.authorizationWords,
          style: Theme.of(context).textTheme.bodyMedium
              ?.copyWith(color: sleeper.authorized ? null : tokens.warning),
        ),
        if (may)
          Wrap(
            spacing: 4,
            children: [
              if (!sleeper.authorized)
                TextButton(
                  onPressed: () => unawaited(_send(row, 'authorize')),
                  child: Text(
                    sleeper.authorization == 'changed'
                        ? 'Authorize the edit'
                        : 'Authorize',
                  ),
                ),
              if (sleeper.authorization != 'waiting')
                TextButton(
                  onPressed: () => unawaited(_revoke(row)),
                  child: const Text('Revoke'),
                ),
              if (sleeper.authorization != 'waiting')
                TextButton(
                  onPressed: () => unawaited(
                    _send(row, sleeper.enabled ? 'disable' : 'enable'),
                  ),
                  child: Text(sleeper.enabled ? 'Disable' : 'Enable'),
                ),
              if (sleeper.authorized)
                TextButton(
                  onPressed: () => unawaited(_runNow(row)),
                  child: const Text('Run now'),
                ),
            ],
          )
        else
          Text(
            'Needs mission.control to change',
            style: Theme.of(context).textTheme.bodySmall
                ?.copyWith(color: tokens.muted),
          ),
      ],
    );
  }
}
