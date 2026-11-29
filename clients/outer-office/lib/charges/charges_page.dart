import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../main.dart';
import '../reports/reports_model.dart';
import '../routes/oo_route.dart';
import '../shell/oo_empty.dart';
import '../shell/oo_freshness.dart';
import '../shell/oo_shell.dart' show OoPage;
import '../theme/oo_icon.dart';
import '../theme/oo_tokens.dart';
import '../assistant/chat_talk.dart';
import 'board_talk.dart';
import 'charges_model.dart';

/// The page width from which the selected charge sits beside the list.
const _splitFrom = 1000.0;

const _tabs = [
  ('live', 'Live'),
  ('decisions', 'Decisions'),
  ('logbook', 'Logbook'),
];

/// The Charges page: M's charge, each Operation's and each Station's, with its Run's state,
/// the Agent and where it runs and when it last woke; the selected charge opens beside the
/// list (under it on a narrow screen) with a way to talk to its Run in the chat, what it decided and its
/// logbook.
class ChargesPage extends StatefulWidget {
  const ChargesPage({
    required this.board,
    required this.route,
    required this.onRoute,
    this.refreshEvery,
    super.key,
  });

  final MissionBoard board;

  /// A Charges route: `charge=m`, `operation_id` or `station_id` selects a charge, and `tab`
  /// picks what the detail shows.
  final OoRoute route;
  final ValueChanged<OoRoute> onRoute;

  /// How often the list is read again while the page is shown; never when null.
  final Duration? refreshEvery;

  @override
  State<ChargesPage> createState() => _ChargesPageState();
}

class _ChargesPageState extends State<ChargesPage> {
  late Future<List<ChargeSummary>> _charges = widget.board.loadCharges();
  Timer? _timer;

  @override
  void initState() {
    super.initState();
    if (widget.refreshEvery case final every?) {
      _timer = Timer.periodic(every, (_) {
        if (widget.board.visible) _refresh();
      });
    }
  }

  @override
  void dispose() {
    _timer?.cancel();
    super.dispose();
  }

  void _refresh() {
    if (!mounted) return;
    setState(() => _charges = widget.board.loadCharges());
  }

  /// The scope the route selects, or null.
  String? get _selected {
    final route = widget.route;
    if (route['charge'] == 'm') return 'm';
    if (route['operation_id'] case final operation?) {
      return 'operation:$operation';
    }
    if (route['station_id'] case final station?) return 'station:$station';
    return null;
  }

  String get _tab => widget.route['tab'] ?? 'live';

  void _select(ChargeSummary charge) =>
      _pick(charge, widget.route['tab'] ?? 'live');

  void _close() => widget.onRoute(OoRoute(OoPage.charges));

  void _pick(ChargeSummary charge, String tab) {
    var route = OoRoute(OoPage.charges);
    for (final MapEntry(:key, :value) in chargeRouteFields(
      charge.scope,
    ).entries) {
      route = route.withField(key, value);
    }
    widget.onRoute(route.withField('tab', tab));
  }

  @override
  Widget build(BuildContext context) => FutureBuilder<List<ChargeSummary>>(
    future: _charges,
    builder: (context, snapshot) {
      if (snapshot.hasError) {
        return OoEmptyState(
          icon: OoIconName.runs,
          title: 'Charges could not be read.',
          body: '${snapshot.error}',
          action: ('Try again', _refresh),
        );
      }
      final charges = snapshot.data;
      if (charges == null) {
        return const Center(child: CircularProgressIndicator());
      }
      if (charges.isEmpty) {
        return const OoEmptyState(
          icon: OoIconName.runs,
          title: 'No charge to show.',
          body:
              'A charge is a standing Run that keeps M\'s area, an Operation '
              'or a Station. The Roster\'s Charges records set them up.',
        );
      }
      return _body(context, charges);
    },
  );

  Widget _body(BuildContext context, List<ChargeSummary> charges) {
    final selected = charges
        .where((charge) => charge.scope == _selected)
        .firstOrNull;
    return LayoutBuilder(
      builder: (context, box) {
        final split = box.maxWidth >= _splitFrom;
        final detail = selected == null
            ? null
            : _ChargeDetail(
                // Keyed so that another charge opens its own tabs.
                key: ValueKey(selected.scope),
                board: widget.board,
                charge: selected,
                tab: _tab,
                onTab: (tab) => _pick(selected, tab),
                onClose: split ? null : _close,
              );
        if (!split && detail != null) return detail;
        final list = ListView(
          padding: const EdgeInsets.all(16),
          children: [
            Align(
              alignment: Alignment.centerRight,
              child: TextButton.icon(
                onPressed: _refresh,
                icon: const Icon(Icons.refresh, size: 18),
                label: const Text('Refresh'),
              ),
            ),
            for (final charge in charges)
              _ChargeCard(
                charge: charge,
                selected: charge.scope == selected?.scope,
                onTap: () => _select(charge),
              ),
          ],
        );
        if (!split) return list;
        return Row(
          children: [
            Expanded(flex: 2, child: list),
            VerticalDivider(width: 1, color: OoTokens.of(context).border),
            Expanded(
              flex: 3,
              child:
                  detail ??
                  Center(
                    child: Text(
                      'Pick a charge to see its Run.',
                      style: TextStyle(color: OoTokens.of(context).muted),
                    ),
                  ),
            ),
          ],
        );
      },
    );
  }
}

class _ChargeCard extends StatelessWidget {
  const _ChargeCard({
    required this.charge,
    required this.selected,
    required this.onTap,
  });

  final ChargeSummary charge;
  final bool selected;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    final text = Theme.of(context).textTheme;
    final muted = text.bodySmall?.copyWith(color: tokens.muted);
    return Card(
      key: ValueKey('charge-${charge.scope}'),
      color: selected ? tokens.raised : null,
      child: InkWell(
        onTap: onTap,
        child: Padding(
          padding: const EdgeInsets.all(14),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Row(
                children: [
                  Expanded(child: Text(charge.title, style: text.titleMedium)),
                  _StateChip(charge.state),
                ],
              ),
              const SizedBox(height: 4),
              Text(charge.agentLine, style: text.bodyMedium),
              const SizedBox(height: 4),
              Text(
                charge.station == null
                    ? 'Not running: no Station holds it'
                    : 'Runs on Station ${charge.station}',
                style: muted,
              ),
              OoTime(charge.lastWake, prefix: 'Last woke '),
              if (charge.contextTokens case final tokens?)
                Text('Conversation: $tokens tokens', style: muted),
              if (charge.lastTurn case final turn? when turn.isNotEmpty)
                Text(
                  turn,
                  maxLines: 2,
                  overflow: TextOverflow.ellipsis,
                  style: muted,
                ),
              Text(
                '${charge.turnsLastHour} turns in the last hour',
                style: muted,
              ),
              if (charge.pendingMessages > 0)
                Text(
                  '${charge.pendingMessages}${charge.pendingMessagesMore ? '+' : ''} '
                  'messages waiting for its next turn',
                  style: muted,
                ),
            ],
          ),
        ),
      ),
    );
  }
}

class _StateChip extends StatelessWidget {
  const _StateChip(this.state);

  final String state;

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    final color = state == 'running' ? tokens.success : tokens.muted;
    return Semantics(
      label: 'Run $state',
      child: Chip(
        label: Text(state, style: TextStyle(color: color)),
        visualDensity: VisualDensity.compact,
        side: BorderSide(color: color),
      ),
    );
  }
}

class _ChargeDetail extends StatelessWidget {
  const _ChargeDetail({
    required this.board,
    required this.charge,
    required this.tab,
    required this.onTab,
    required this.onClose,
    super.key,
  });

  final MissionBoard board;
  final ChargeSummary charge;
  final String tab;
  final ValueChanged<String> onTab;
  final VoidCallback? onClose;

  @override
  Widget build(BuildContext context) {
    final text = Theme.of(context).textTheme;
    return Padding(
      padding: const EdgeInsets.all(16),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (onClose != null)
            Align(
              alignment: Alignment.centerLeft,
              child: TextButton.icon(
                onPressed: onClose,
                icon: const Icon(Icons.arrow_back, size: 18),
                label: const Text('Back to Charges'),
              ),
            ),
          Semantics(
            header: true,
            child: Text('${charge.title}\'s charge', style: text.titleLarge),
          ),
          if (charge.canInterrupt) ...[
            const SizedBox(height: 8),
            _RunNow(board: board, charge: charge),
          ],
          const SizedBox(height: 8),
          Wrap(
            spacing: 8,
            children: [
              for (final (id, label) in _tabs)
                ChoiceChip(
                  key: ValueKey('charge-tab-$id'),
                  label: Text(label),
                  selected: tab == id,
                  onSelected: (_) => onTab(id),
                ),
            ],
          ),
          const SizedBox(height: 8),
          Expanded(
            child: switch (tab) {
              'decisions' => _Decisions(board: board, charge: charge),
              'logbook' => _Logbook(board: board, charge: charge),
              _ => _Live(board: board, charge: charge),
            },
          ),
        ],
      ),
    );
  }
}

class _Live extends StatelessWidget {
  const _Live({required this.board, required this.charge});

  final MissionBoard board;
  final ChargeSummary charge;

  @override
  Widget build(BuildContext context) {
    final token = board.accessToken;
    if (!charge.canConverse || token == null) {
      return Text(
        'You may see this charge but not attach to it: attaching needs '
        'charge.converse on ${charge.title}.',
        style: TextStyle(color: OoTokens.of(context).muted),
      );
    }
    if (!charge.held) {
      return Text(
        'No Station holds this charge, so its Run is not running. Attaching '
        'is possible once one does.',
        style: TextStyle(color: OoTokens.of(context).muted),
      );
    }
    final open = RunTalkScope.maybeOf(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      spacing: 12,
      children: [
        Text(
          "Talk to this charge's Run in the chat: read what it shows, type to it "
          'and answer what it asks.',
          style: TextStyle(color: OoTokens.of(context).muted),
        ),
        FilledButton.icon(
          key: const ValueKey('charge-open-chat'),
          onPressed: open == null ? null : () => open(BoardTalk.charge(charge)),
          icon: const Icon(Icons.forum_outlined, size: 18),
          label: const Text('Open in chat'),
        ),
      ],
    );
  }
}

/// A charge's logbook, read apart from the list since it needs `charge.converse`.
class _Logbook extends StatelessWidget {
  const _Logbook({required this.board, required this.charge});

  final MissionBoard board;
  final ChargeSummary charge;

  @override
  Widget build(BuildContext context) => _WithDetail(
    board: board,
    charge: charge,
    builder: (context, detail) {
      if (detail.logbook.isEmpty) {
        return const Text('Its logbook has no entry yet.');
      }
      return ListView(
        children: [
          for (final line in detail.logbook.reversed)
            ListTile(
              dense: true,
              title: Text(line.text),
              subtitle: Row(
                children: [
                  Text(line.kind),
                  const SizedBox(width: 8),
                  OoTime(line.at),
                ],
              ),
            ),
        ],
      );
    },
  );
}

/// What a charge decided: what it said at each wake and, for an Operation's, the Reports it
/// assessed.
class _Decisions extends StatelessWidget {
  const _Decisions({required this.board, required this.charge});

  final MissionBoard board;
  final ChargeSummary charge;

  Future<List<ReportSummary>> _assessed() async {
    if (charge.operationId == null) return const [];
    try {
      final listing = await board.loadReports();
      return [
        for (final report in listing.reports)
          if (report.assessment?.by == 'charge:${charge.scope}') report,
      ];
    } on Object {
      return const [];
    }
  }

  @override
  Widget build(BuildContext context) => _WithDetail(
    board: board,
    charge: charge,
    builder: (context, detail) => FutureBuilder<List<ReportSummary>>(
      future: _assessed(),
      builder: (context, snapshot) {
        final reports = snapshot.data ?? const [];
        final turns = [
          for (final line in detail.logbook.reversed)
            if (line.kind == 'turn') line,
        ];
        if (reports.isEmpty && turns.isEmpty) {
          return const Text('It has made no decision yet.');
        }
        return ListView(
          children: [
            for (final report in reports)
              ListTile(
                dense: true,
                title: Text(report.title ?? report.id),
                subtitle: Text(
                  '${report.assessment!.verdict}'
                  '${report.assessment!.comment == null ? '' : ': ${report.assessment!.comment}'}',
                ),
              ),
            for (final line in turns)
              ListTile(
                dense: true,
                title: Text(line.text),
                subtitle: OoTime(line.at),
              ),
          ],
        );
      },
    ),
  );
}

/// Reads [charge]'s detail (its logbook) and builds from it, or says why it cannot.
class _WithDetail extends StatefulWidget {
  const _WithDetail({
    required this.board,
    required this.charge,
    required this.builder,
  });

  final MissionBoard board;
  final ChargeSummary charge;
  final Widget Function(BuildContext, ChargeSummary) builder;

  @override
  State<_WithDetail> createState() => _WithDetailState();
}

class _WithDetailState extends State<_WithDetail> {
  late final Future<ChargeSummary>? _detail = widget.charge.canConverse
      ? widget.board.loadCharge(widget.charge.scope)
      : null;

  @override
  Widget build(BuildContext context) {
    final detail = _detail;
    if (detail == null) {
      return Text(
        'Its logbook is for those who may converse with it: charge.converse on '
        '${widget.charge.title}.',
        style: TextStyle(color: OoTokens.of(context).muted),
      );
    }
    return FutureBuilder<ChargeSummary>(
      future: detail,
      builder: (context, snapshot) {
        if (snapshot.hasError) return Text('${snapshot.error}');
        final read = snapshot.data;
        if (read == null) {
          return const Center(child: CircularProgressIndicator());
        }
        return widget.builder(context, read);
      },
    );
  }
}

/// "Run now": asks the Station that holds [charge] to take its next turn at once, as if its timer
/// had fired, and says what came of it. Shown to a person who holds the control of its scope.
class _RunNow extends StatefulWidget {
  const _RunNow({required this.board, required this.charge});

  final MissionBoard board;
  final ChargeSummary charge;

  @override
  State<_RunNow> createState() => _RunNowState();
}

class _RunNowState extends State<_RunNow> {
  var _asking = false;
  String? _said;

  Future<void> _ask() async {
    setState(() {
      _asking = true;
      _said = null;
    });
    String said;
    try {
      said = switch (await widget.board.wakeCharge(widget.charge.scope)) {
        'running' => 'A turn is already running; no second one was asked for.',
        'pending' => 'A run is already waiting for the Station to take it.',
        _ => 'Asked to run now: the Station takes it at its next check-in.',
      };
    } on Object catch (error) {
      said = '$error';
    }
    if (!mounted) return;
    setState(() {
      _asking = false;
      _said = said;
    });
  }

  Future<void> _restart() async {
    setState(() {
      _asking = true;
      _said = null;
    });
    String said;
    try {
      said = switch (await widget.board.restartCharge(widget.charge.scope)) {
        'pending' => 'A restart is already waiting for the Station to take it.',
        _ =>
          'Asked to restart: its next turn starts a fresh Run with its '
              'logbook, after any turn under way.',
      };
    } on Object catch (error) {
      said = '$error';
    }
    if (!mounted) return;
    setState(() {
      _asking = false;
      _said = said;
    });
  }

  @override
  Widget build(BuildContext context) {
    final muted = TextStyle(color: OoTokens.of(context).muted);
    final held = widget.charge.held;
    return Row(
      spacing: 12,
      children: [
        OutlinedButton.icon(
          key: const ValueKey('charge-run-now'),
          onPressed: held && !_asking ? _ask : null,
          icon: const Icon(Icons.play_arrow, size: 18),
          label: const Text('Run now'),
        ),
        OutlinedButton.icon(
          key: const ValueKey('charge-restart'),
          onPressed: held && !_asking ? _restart : null,
          icon: const Icon(Icons.restart_alt, size: 18),
          label: const Text('Restart'),
        ),
        Expanded(
          child: Text(
            _said ??
                (held
                    ? (widget.charge.turnUnderWay ? 'A turn is running.' : '')
                    : 'No Station holds this charge, so nothing can run it.'),
            key: const ValueKey('charge-run-now-said'),
            style: muted,
          ),
        ),
      ],
    );
  }
}

/// The charge of one [scope] (`station:ID`, `operation:ID` or `m`) where a hub shows it: its
/// Run live, what it decided and its logbook, the way the Charges page draws them. The tab
/// inside is the widget's own, so the hub's `tab=` stays the hub's.
class ChargeOfScope extends StatefulWidget {
  const ChargeOfScope({required this.board, required this.scope, super.key});

  final MissionBoard board;
  final String scope;

  @override
  State<ChargeOfScope> createState() => _ChargeOfScopeState();
}

class _ChargeOfScopeState extends State<ChargeOfScope> {
  late Future<List<ChargeSummary>> _charges = widget.board.loadCharges();
  String _tab = 'live';

  @override
  Widget build(BuildContext context) => FutureBuilder<List<ChargeSummary>>(
    future: _charges,
    builder: (context, snapshot) {
      if (snapshot.hasError) {
        return OoEmptyState(
          icon: OoIconName.runs,
          title: 'The charge could not be read.',
          body: '${snapshot.error}',
          action: (
            'Try again',
            () => setState(() => _charges = widget.board.loadCharges()),
          ),
        );
      }
      final charges = snapshot.data;
      if (charges == null) {
        return const Center(child: CircularProgressIndicator());
      }
      final charge = charges
          .where((charge) => charge.scope == widget.scope)
          .firstOrNull;
      if (charge == null) {
        return const OoEmptyState(
          icon: OoIconName.runs,
          title: 'No charge keeps this area.',
          body:
              "A charge is a standing Run that keeps an area. The Roster's "
              'Charges records set them up.',
        );
      }
      return _ChargeDetail(
        key: ValueKey(charge.scope),
        board: widget.board,
        charge: charge,
        tab: _tab,
        onTab: (tab) => setState(() => _tab = tab),
        onClose: null,
      );
    },
  );
}
