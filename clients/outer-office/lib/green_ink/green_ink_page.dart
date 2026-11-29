import '../shell/operation_names.dart';

import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../assistant/assistant_view.dart' show diffLines;
import '../forms/form_host.dart' show OoFormModel, OoFormView, ooFormModel;
import '../held/held_briefs_page.dart' show revealInvisible;
import '../main.dart';
import '../routes/oo_filters.dart';
import '../routes/oo_route.dart';
import '../routes/oo_scope.dart';
import '../shell/oo_freshness.dart';
import '../shell/oo_empty.dart';
import '../shell/oo_link.dart';
import '../shell/oo_markdown.dart';
import '../theme/oo_icon.dart';
import 'green_ink_reason.dart';

export 'green_ink_reason.dart' show GreenInkLink, SourcePageSummary;

/// One bounded option an Agent offers on a green ink request.
@immutable
class GreenInkOption {
  const GreenInkOption({
    required this.id,
    required this.title,
    required this.target,
    this.detail = '',
  });

  final String id;

  /// The Agent's own words: untrusted title.
  final String title;
  final String target;

  /// The Agent's own words: untrusted Markdown.
  final String detail;

  factory GreenInkOption.fromJson(Map<String, dynamic> json) => GreenInkOption(
    id: json['id'] as String,
    title: json['title'] as String,
    target: json['target'] as String,
    detail: json['detail'] as String? ?? '',
  );
}

/// An earlier revision of a green ink request after rework.
@immutable
class GreenInkRevision {
  const GreenInkRevision({
    required this.revision,
    required this.target,
    required this.reason,
    this.options = const [],
    this.at = 0,
  });

  final int revision;
  final String target;
  final String reason;
  final List<GreenInkOption> options;
  final double at;

  factory GreenInkRevision.fromJson(Map<String, dynamic> json) =>
      GreenInkRevision(
        revision: json['revision'] as int,
        target: json['target'] as String,
        reason: json['reason'] as String,
        options: [
          for (final option in json['options'] as List<dynamic>? ?? const [])
            GreenInkOption.fromJson(option as Map<String, dynamic>),
        ],
        at: (json['at'] as num?)?.toDouble() ?? 0,
      );
}

/// One message in a green ink request's thread.
@immutable
class GreenInkThreadEntry {
  const GreenInkThreadEntry({
    required this.at,
    required this.by,
    required this.kind,
    required this.text,
    this.revision = 1,
  });

  final double at;
  final String by;

  /// `rework`, `say`, or `reply`.
  final String kind;
  final String text;
  final int revision;

  factory GreenInkThreadEntry.fromJson(Map<String, dynamic> json) =>
      GreenInkThreadEntry(
        at: (json['at'] as num).toDouble(),
        by: json['by'] as String,
        kind: json['kind'] as String,
        text: json['text'] as String,
        revision: json['revision'] as int? ?? 1,
      );
}

/// An Agent's request to take one irreversible step, waiting for green ink.
@immutable
class GreenInkRequestSummary {
  const GreenInkRequestSummary({
    required this.id,
    required this.operationId,
    required this.missionId,
    required this.runId,
    required this.agent,
    required this.kind,
    required this.target,
    required this.reason,
    required this.requestedAt,
    required this.expiresAt,
    this.links = const [],
    this.revision = 1,
    this.earlier = const [],
    this.thread = const [],
    this.awaiting = 'person',
    this.options = const [],
    this.question = false,
    this.title,
    this.form,
  });

  final String id;
  final String operationId;
  final String missionId;
  final String runId;
  final String agent;

  /// `push`, `merge`, `release`, `delete`, `clearance`, `question`, or a kind the Operation adds.
  final String kind;
  final String target;

  /// The Agent's own words: untrusted Markdown.
  final String reason;

  /// What the request is about, as the Agent named it: untrusted too.
  final List<GreenInkLink> links;
  final double requestedAt;

  /// When the request expires as refused.
  final double expiresAt;
  final int revision;
  final List<GreenInkRevision> earlier;
  final List<GreenInkThreadEntry> thread;

  /// `person` or `agent`.
  final String awaiting;
  final List<GreenInkOption> options;
  final bool question;
  final String? title;
  final Map<String, Object?>? form;

  factory GreenInkRequestSummary.fromJson(Map<String, dynamic> json) {
    final scope = json['scope'] as Map<String, dynamic>;
    final rawForm = json['form'];
    return GreenInkRequestSummary(
      id: json['id'] as String,
      operationId: json['operation'] as String,
      missionId: json['mission'] as String,
      runId: json['run'] as String,
      agent: json['agent'] as String,
      kind: scope['kind'] as String,
      target: scope['target'] as String,
      reason: json['reason'] as String,
      links: [
        for (final link in json['links'] as List<dynamic>? ?? const [])
          GreenInkLink.fromJson(link as Map<String, dynamic>),
      ],
      requestedAt: (json['requested_at'] as num).toDouble(),
      expiresAt: (json['expires_at'] as num).toDouble(),
      revision: json['revision'] as int? ?? 1,
      earlier: [
        for (final rev in json['earlier'] as List<dynamic>? ?? const [])
          GreenInkRevision.fromJson(rev as Map<String, dynamic>),
      ],
      thread: [
        for (final entry in json['thread'] as List<dynamic>? ?? const [])
          GreenInkThreadEntry.fromJson(entry as Map<String, dynamic>),
      ],
      awaiting: json['awaiting'] as String? ?? 'person',
      options: [
        for (final option in json['options'] as List<dynamic>? ?? const [])
          GreenInkOption.fromJson(option as Map<String, dynamic>),
      ],
      question: json['question'] as bool? ?? false,
      title: json['title'] as String?,
      form: rawForm is Map
          ? Map<String, Object?>.from(rawForm.cast<String, Object?>())
          : null,
    );
  }
}

/// A request that expired with no decision.
@immutable
class ExpiredGreenInkSummary {
  const ExpiredGreenInkSummary({
    required this.request,
    required this.expiredAt,
  });

  final GreenInkRequestSummary request;
  final double expiredAt;

  factory ExpiredGreenInkSummary.fromJson(Map<String, dynamic> json) =>
      ExpiredGreenInkSummary(
        request: GreenInkRequestSummary.fromJson(
          json['request'] as Map<String, dynamic>,
        ),
        expiredAt: (json['at'] as num).toDouble(),
      );
}

/// A standing approval of a kind of step.
@immutable
class ClassAuthorizationSummary {
  const ClassAuthorizationSummary({
    required this.id,
    required this.kinds,
    required this.targetPattern,
    required this.agents,
    required this.roles,
    required this.clearanceMin,
    required this.uses,
    required this.expiresAt,
    required this.signer,
    this.maxUses,
    this.revokedBy,
  });

  final String id;
  final List<String> kinds;
  final String targetPattern;
  final List<String> agents;
  final List<String> roles;
  final String clearanceMin;
  final int? maxUses;
  final int uses;
  final double expiresAt;
  final String signer;
  final String? revokedBy;

  factory ClassAuthorizationSummary.fromJson(Map<String, dynamic> json) =>
      ClassAuthorizationSummary(
        id: json['id'] as String,
        kinds: [for (final kind in json['kinds'] as List<dynamic>) '$kind'],
        targetPattern: json['target_pattern'] as String,
        agents: [
          for (final agent in json['agents'] as List<dynamic>? ?? const [])
            '$agent',
        ],
        roles: [
          for (final role in json['roles'] as List<dynamic>? ?? const [])
            '$role',
        ],
        clearanceMin: json['clearance_min'] as String,
        maxUses: json['max_uses'] as int?,
        uses: json['uses'] as int? ?? 0,
        expiresAt: (json['expires_at'] as num).toDouble(),
        signer: json['signer'] as String,
        revokedBy: (json['revoked'] as Map<String, dynamic>?)?['by'] as String?,
      );

  /// `revoked`, `expired`, `used up` or `live` at [now] (Unix seconds).
  String status(double now) {
    if (revokedBy != null) return 'revoked';
    if (expiresAt <= now) return 'expired';
    if (maxUses case final max? when uses >= max) return 'used up';
    return 'live';
  }
}

/// How long an approval lasts, as the signer may choose it.
const approvalLifetimes = <(String, int)>[
  ('15 minutes', 15 * 60),
  ('1 hour', 60 * 60),
  ('4 hours', 4 * 60 * 60),
  ('24 hours', 24 * 60 * 60),
];

double _now() => DateTime.now().millisecondsSinceEpoch / 1000;

/// What one read of a page's Operations gave: rows with their Operation, and what failed.
typedef _Read<T> = ({List<(String, T)> rows, Map<String, String> failed});

/// The Green ink inbox: steps Agents wait to take, each approved for a chosen time or
/// rejected with a reason. Needs `approval.decide`.
///
/// The [route] (page `green_ink`) names the Operation and may narrow the inbox to one
/// `request_id`.
class GreenInkPage extends StatefulWidget {
  const GreenInkPage({
    required this.board,
    required this.route,
    required this.onRoute,
    super.key,
  });

  final MissionBoard board;
  final OoRoute route;
  final ValueChanged<OoRoute> onRoute;

  @override
  State<GreenInkPage> createState() => _GreenInkPageState();
}

class _GreenInkPageState extends State<GreenInkPage> {
  Future<_Read<GreenInkRequestSummary>>? _requests;
  bool _deciding = false;

  OoScope get _scope =>
      OoScope(widget.route, widget.board.greenInkInboxOperations);

  @override
  void initState() {
    super.initState();
    _reload();
  }

  @override
  void didUpdateWidget(GreenInkPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.route['operation_id'] != widget.route['operation_id']) {
      _reload();
    }
  }

  void _reload() {
    final shown = _scope.shown;
    setState(() {
      _requests = shown.isEmpty
          ? null
          : readEach(shown, widget.board.loadGreenInk, const []);
    });
  }

  Future<void> _ask(
    GreenInkRequestSummary request, {
    required bool approve,
    String? option,
    Map<String, Object?>? answers,
  }) async {
    final decision = await showDialog<_Decision>(
      context: context,
      builder: (context) =>
          _DecisionDialog(request: request, approve: approve, option: option),
    );
    if (decision == null || !mounted) return;
    await _runAction(
      () => widget.board.decideGreenInk(
        operationId: request.operationId,
        requestId: request.id,
        approve: approve,
        expiresInSecs: approve ? decision.lifetime : null,
        note: decision.note,
        option: approve ? option : null,
        answers: approve ? answers : null,
      ),
      approve ? 'Signed in green ink.' : 'Step rejected.',
    );
  }

  Future<void> _runAction(
    Future<void> Function() action,
    String successMessage,
  ) async {
    setState(() => _deciding = true);
    try {
      await action();
      if (!mounted) return;
      _reload();
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text(successMessage)));
    } on Object catch (error) {
      if (mounted) {
        ScaffoldMessenger.of(context)
            .showSnackBar(SnackBar(content: Text(error.toString())));
      }
    } finally {
      if (mounted) setState(() => _deciding = false);
    }
  }

  Future<void> _promptRework(GreenInkRequestSummary request) async {
    final note = await showDialog<String>(
      context: context,
      builder: (_) => _PromptDialog(
        title: 'Send back to Agent?',
        body:
            'Tell ${request.agent} what to change before asking again for '
            '${request.kind} ${request.target}.',
        label: 'Note for the Agent (required)',
        confirmLabel: 'Send back',
      ),
    );
    if (note == null || !mounted) return;
    await _runAction(
      () => widget.board.reworkGreenInk(
        operationId: request.operationId,
        requestId: request.id,
        note: note,
      ),
      'Sent back to Agent for rework.',
    );
  }

  Future<void> _promptSay(GreenInkRequestSummary request) async {
    final text = await showDialog<String>(
      context: context,
      builder: (_) => _PromptDialog(
        title: 'Talk over request',
        body:
            'Ask ${request.agent} about ${request.kind} ${request.target} '
            'without approving or rejecting it.',
        label: 'Message (required)',
        confirmLabel: 'Send',
      ),
    );
    if (text == null || !mounted) return;
    await _runAction(
      () => widget.board.sayGreenInk(
        operationId: request.operationId,
        requestId: request.id,
        text: text,
      ),
      'Sent message to Agent.',
    );
  }

  Future<void> _submitQuestionAnswers(
    GreenInkRequestSummary request,
    Map<String, Object?> answers,
  ) => _runAction(
    () => widget.board.answerGreenInk(
      operationId: request.operationId,
      requestId: request.id,
      answers: answers,
    ),
    'Answers submitted.',
  );

  @override
  Widget build(BuildContext context) {
    final operations = widget.board.greenInkInboxOperations;
    final scope = _scope;
    final operationId = scope.operation;
    if (operations.isEmpty) {
      return const Center(
        child: Text(
          'No Operations grant approval.decide or mission.read to this account.',
        ),
      );
    }
    final picker = OoOperationPicker(
      scope: scope,
      onRoute: widget.onRoute,
      narrower: const ['request_id'],
    );
    final filters = OoFilterBar(
      route: widget.route,
      onRoute: widget.onRoute,
      padding: const EdgeInsets.only(top: 8),
    );
    if (scope.unreadable) {
      return Padding(
        padding: const EdgeInsets.all(24),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            picker,
            filters,
            Expanded(
              child: Center(
                child: Text(
                  'Operation ${OperationNames.of('${widget.route['operation_id']}')} does not grant '
                  'approval.decide to this account.',
                ),
              ),
            ),
          ],
        ),
      );
    }
    final requestId = widget.route['request_id'];
    return Padding(
      padding: const EdgeInsets.all(24),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          picker,
          filters,
          const SizedBox(height: 16),
          Row(
            children: [
              Expanded(
                child: Text(
                  'Irreversible steps wait here for a person to sign.',
                  style: Theme.of(context).textTheme.titleMedium,
                ),
              ),
              IconButton(
                tooltip: 'Refresh green ink',
                onPressed: _deciding ? null : _reload,
                icon: const Icon(Icons.refresh),
              ),
            ],
          ),
          if (widget.board.demo)
            const Chip(label: Text('Demo data: decisions are off')),
          const SizedBox(height: 8),
          Expanded(
            child: FutureBuilder<_Read<GreenInkRequestSummary>>(
              future: _requests,
              builder: (context, snapshot) {
                if (snapshot.hasError) {
                  return Center(child: Text(snapshot.error.toString()));
                }
                if (!snapshot.hasData) {
                  return const Center(child: CircularProgressIndicator());
                }
                final read = snapshot.data!;
                final several = scope.shown.length > 1;
                final agent = widget.route['agent'];
                final mission = widget.route['mission_id'];
                final requests = [
                  for (final (_, request) in read.rows)
                    if ((requestId == null || request.id == requestId) &&
                        (agent == null || request.agent == agent) &&
                        (mission == null || request.missionId == mission))
                      request,
                ];
                final narrow = OoAddFilter(
                  route: widget.route,
                  onRoute: widget.onRoute,
                  choices: [
                    (
                      field: 'agent',
                      values: [for (final (_, r) in read.rows) r.agent],
                    ),
                    (
                      field: 'mission_id',
                      values: [for (final (_, r) in read.rows) r.missionId],
                    ),
                  ],
                );
                if (requests.isEmpty && read.failed.isNotEmpty && !several) {
                  return Center(child: Text(read.failed.values.single));
                }
                final failures = read.failed.isEmpty
                    ? null
                    : OoReadFailures(failed: read.failed, several: several);
                if (requests.isEmpty) {
                  final empty = OoEmptyState(
                    icon: OoIconName.greenInk,
                    title: switch ((requestId, operationId)) {
                      (null, _) => 'No steps are waiting for green ink.',
                      (_, null) =>
                        'Request $requestId is not waiting in an Operation '
                            'you may sign for.',
                      (_, _) =>
                        'Request $requestId is not waiting in Operation '
                            '$operationId.',
                    },
                    body:
                        'An Agent asks here before an irreversible step, such as a push, '
                        'and waits for your signature.',
                  );
                  return Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      narrow,
                      ?failures,
                      Expanded(child: empty),
                    ],
                  );
                }
                final list = ListView.separated(
                  itemCount: requests.length,
                  separatorBuilder: (context, index) =>
                      const SizedBox(height: 8),
                  itemBuilder: (context, index) {
                    final request = requests[index];
                    return _GreenInkCard(
                      key: ValueKey('${request.id}@${request.revision}'),
                      request: request,
                      operationId: operationId,
                      board: widget.board,
                      deciding: _deciding,
                      onApprove: (option, answers) => _ask(
                        request,
                        approve: true,
                        option: option,
                        answers: answers,
                      ),
                      onReject: () => _ask(request, approve: false),
                      onRework: () => _promptRework(request),
                      onSay: () => _promptSay(request),
                      onAnswerQuestion: (answers) =>
                          _submitQuestionAnswers(request, answers),
                    );
                  },
                );
                return Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    narrow,
                    ?failures,
                    Expanded(child: list),
                  ],
                );
              },
            ),
          ),
        ],
      ),
    );
  }
}

/// The requests no one decided before they expired. One can be re-armed: it waits for a decision
/// again, and its Mission with it. Needs `approval.decide`.
///
/// The [route] (page `green_ink`) names the Operation.
class ExpiredGreenInkPage extends StatefulWidget {
  const ExpiredGreenInkPage({
    required this.board,
    required this.route,
    required this.onRoute,
    super.key,
  });

  final MissionBoard board;
  final OoRoute route;
  final ValueChanged<OoRoute> onRoute;

  @override
  State<ExpiredGreenInkPage> createState() => _ExpiredGreenInkPageState();
}

class _ExpiredGreenInkPageState extends State<ExpiredGreenInkPage> {
  Future<List<_Read<ExpiredGreenInkSummary>>>? _records;
  bool _rearming = false;

  OoScope get _scope => OoScope(widget.route, widget.board.greenInkOperations);

  @override
  void initState() {
    super.initState();
    _reload();
  }

  @override
  void didUpdateWidget(ExpiredGreenInkPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.route['operation_id'] != widget.route['operation_id']) {
      _reload();
    }
  }

  void _reload() {
    final shown = _scope.shown;
    setState(() {
      _records = shown.isEmpty
          ? null
          : Future.wait([
              readEach(shown, widget.board.loadExpiredGreenInk, const []),
              readEach(shown, widget.board.loadRejectedGreenInk, const []),
            ]);
    });
  }

  Future<void> _rearm(GreenInkRequestSummary request, {bool ask = true}) async {
    var note = '';
    if (ask) {
      final given = await showDialog<String>(
        context: context,
        builder: (context) => _RearmDialog(request: request),
      );
      if (given == null || !mounted) return;
      note = given;
    }
    setState(() => _rearming = true);
    try {
      await widget.board.rearmGreenInk(
        operationId: request.operationId,
        requestId: request.id,
        note: note.trim().isEmpty ? null : note.trim(),
      );
      if (!mounted) return;
      _reload();
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(content: Text('It is waiting for a decision again.')),
      );
    } on Object catch (error) {
      if (mounted) {
        ScaffoldMessenger.of(context)
            .showSnackBar(SnackBar(content: Text(error.toString())));
      }
    } finally {
      if (mounted) setState(() => _rearming = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final operations = widget.board.greenInkOperations;
    final scope = _scope;
    if (operations.isEmpty) {
      return const Center(
        child: Text('No Operations grant approval.decide to this account.'),
      );
    }
    final picker = OoOperationPicker(scope: scope, onRoute: widget.onRoute);
    if (scope.unreadable) {
      return Padding(
        padding: const EdgeInsets.all(24),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            picker,
            Expanded(
              child: Center(
                child: Text(
                  'Operation ${OperationNames.of('${widget.route['operation_id']}')} does not grant '
                  'approval.decide to this account.',
                ),
              ),
            ),
          ],
        ),
      );
    }
    return Padding(
      padding: const EdgeInsets.all(24),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          picker,
          const SizedBox(height: 16),
          Row(
            children: [
              Expanded(
                child: Text(
                  'Steps no one decided in time. They count as refused until re-armed.',
                  style: Theme.of(context).textTheme.titleMedium,
                ),
              ),
              IconButton(
                tooltip: 'Refresh expired green ink',
                onPressed: _rearming ? null : _reload,
                icon: const Icon(Icons.refresh),
              ),
            ],
          ),
          const SizedBox(height: 8),
          Expanded(
            child: FutureBuilder<List<_Read<ExpiredGreenInkSummary>>>(
              future: _records,
              builder: (context, snapshot) {
                if (snapshot.hasError) {
                  return Center(child: Text(snapshot.error.toString()));
                }
                if (!snapshot.hasData) {
                  return const Center(child: CircularProgressIndicator());
                }
                final read = snapshot.data![0];
                final rejected = snapshot.data![1];
                final several = scope.shown.length > 1;
                if (read.rows.isEmpty && read.failed.isNotEmpty && !several) {
                  return Center(child: Text(read.failed.values.single));
                }
                if (read.rows.isEmpty &&
                    read.failed.isEmpty &&
                    rejected.rows.isEmpty) {
                  return const OoEmptyState(
                    icon: OoIconName.greenInk,
                    title: 'No step has expired without a decision.',
                    body:
                        'A request no one decides before it expires counts as refused '
                        'and is kept here.',
                  );
                }
                return ListView(
                  children: [
                    if (read.failed.isNotEmpty)
                      OoReadFailures(failed: read.failed, several: several),
                    for (final (_, record) in read.rows)
                      _ExpiredCard(
                        board: widget.board,
                        record: record,
                        onRearm: _rearming || widget.board.demo
                            ? null
                            : () => _rearm(record.request),
                      ),
                    if (rejected.rows.isNotEmpty)
                      Padding(
                        padding: const EdgeInsets.symmetric(vertical: 8),
                        child: Text(
                          'Rejected. A rejection stands until it is reopened.',
                          style: Theme.of(context).textTheme.titleMedium,
                        ),
                      ),
                    for (final (_, record) in rejected.rows)
                      _ExpiredCard(
                        board: widget.board,
                        record: record,
                        decided: 'rejected ',
                        action: 'Reopen',
                        onRearm: _rearming || widget.board.demo
                            ? null
                            : () => _rearm(record.request, ask: false),
                      ),
                  ],
                );
              },
            ),
          ),
        ],
      ),
    );
  }
}

class _ExpiredCard extends StatelessWidget {
  const _ExpiredCard({
    required this.board,
    required this.record,
    required this.onRearm,
    this.decided = 'expired ',
    this.action = 'Re-arm…',
  });

  final MissionBoard board;
  final ExpiredGreenInkSummary record;
  final VoidCallback? onRearm;
  final String decided;
  final String action;

  @override
  Widget build(BuildContext context) {
    final request = record.request;
    return Card(
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              '${request.kind} · ${request.target}',
              style: Theme.of(context).textTheme.titleMedium,
            ),
            const SizedBox(height: 4),
            Wrap(
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                OoLinkLine([
                  (
                    'Agent ${request.agent}',
                    OoLinkTo.agent(
                      request.agent,
                      operation: request.operationId,
                    ),
                  ),
                  (
                    'Mission ${board.handleOf(request.operationId, request.missionId)}',
                    OoLinkTo.mission(request.operationId, request.missionId),
                  ),
                ], style: DefaultTextStyle.of(context).style),
                const Text(' · '),
                OoTime(
                  record.expiredAt,
                  prefix: decided,
                  style: DefaultTextStyle.of(context).style,
                ),
              ],
            ),
            const SizedBox(height: 8),
            GreenInkReason(
              reason: request.reason,
              links: request.links,
              sources: board.loadSourcePages(request.operationId),
              readAll: () =>
                  board.loadGreenInkDocument(request.operationId, request.id),
            ),
            const SizedBox(height: 8),
            OutlinedButton(onPressed: onRearm, child: Text(action)),
          ],
        ),
      ),
    );
  }
}

class _RearmDialog extends StatefulWidget {
  const _RearmDialog({required this.request});

  final GreenInkRequestSummary request;

  @override
  State<_RearmDialog> createState() => _RearmDialogState();
}

class _RearmDialogState extends State<_RearmDialog> {
  final _note = TextEditingController();

  @override
  void dispose() {
    _note.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final request = widget.request;
    return AlertDialog(
      title: const Text('Re-arm this request?'),
      content: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            '${request.agent} waits again for a decision to ${request.kind} '
            '${request.target} in Mission ${request.missionId}.',
          ),
          TextField(
            controller: _note,
            decoration: const InputDecoration(labelText: 'Why (recorded)'),
          ),
        ],
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.of(context).pop(),
          child: const Text('Cancel'),
        ),
        FilledButton(
          onPressed: () => Navigator.of(context).pop(_note.text),
          child: const Text('Re-arm'),
        ),
      ],
    );
  }
}

/// What the signer chose: how long an approval lasts, and what to tell the Agent.
typedef _Decision = ({int lifetime, String? note});

class _GreenInkCard extends StatefulWidget {
  const _GreenInkCard({
    super.key,
    required this.request,
    required this.operationId,
    required this.board,
    required this.deciding,
    required this.onApprove,
    required this.onReject,
    required this.onRework,
    required this.onSay,
    required this.onAnswerQuestion,
  });

  final GreenInkRequestSummary request;
  final String? operationId;
  final MissionBoard board;
  final bool deciding;
  final void Function(String? option, Map<String, Object?>? answers) onApprove;
  final VoidCallback onReject;
  final VoidCallback onRework;
  final VoidCallback onSay;
  final void Function(Map<String, Object?> answers) onAnswerQuestion;

  @override
  State<_GreenInkCard> createState() => _GreenInkCardState();
}

class _GreenInkCardState extends State<_GreenInkCard> {
  String? _selectedOption;
  OoFormModel? _formModel;
  Map<String, String> _formProblems = const {};
  String? _formProblem;
  bool _showDiff = false;

  @override
  void initState() {
    super.initState();
    _initForm();
  }

  @override
  void didUpdateWidget(_GreenInkCard oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.request.id != widget.request.id ||
        oldWidget.request.revision != widget.request.revision) {
      _selectedOption = null;
      _initForm();
    }
  }

  void _initForm() {
    final form = widget.request.form;
    _formProblems = const {};
    _formProblem = null;
    _formModel = form == null ? null : ooFormModel(schema: form);
  }

  (Map<String, Object?>?, bool) _validateForm() {
    final model = _formModel;
    if (model == null) return (null, true);
    final issues = <String, String>{};
    final raw = model.value(issues: issues);
    final out = Map<String, Object?>.from((raw as Map).cast<String, Object?>());
    final schema = widget.request.form;
    if (schema != null) {
      final props = schema['properties'];
      if (props is Map) {
        for (final entry in props.entries) {
          final key = entry.key;
          final prop = entry.value;
          if (key is String &&
              !out.containsKey(key) &&
              prop is Map &&
              prop.containsKey('default')) {
            out[key] = prop['default'];
          }
        }
      }
      final requiredFields = schema['required'];
      if (requiredFields is List) {
        for (final key in requiredFields) {
          if (key is String &&
              (!out.containsKey(key) ||
                  out[key] == null ||
                  (out[key] is String && (out[key]! as String).isEmpty))) {
            issues.putIfAbsent(key, () => 'This field is required.');
          }
        }
      }
    }
    if (issues.isNotEmpty) {
      setState(() {
        _formProblems = issues;
        _formProblem = 'Some fields need another look.';
      });
      return (null, false);
    }
    setState(() {
      _formProblems = const {};
      _formProblem = null;
    });
    return (out, true);
  }

  @override
  Widget build(BuildContext context) {
    final request = widget.request;
    final theme = Theme.of(context);
    final waitingOnAgent = request.awaiting == 'agent';
    final canDecide = widget.board.canDecideGreenInk(request.operationId);
    final canAnswerQuestion =
        request.question &&
        widget.board.canAnswerGreenInkQuestions(request.operationId);
    final busy = widget.deciding || widget.board.demo || waitingOnAgent;

    return Card(
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Wrap(
              spacing: 8,
              runSpacing: 4,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                Text(
                  request.question
                      ? 'Question · ${revealInvisible(request.title ?? request.target)}'
                      : '${request.kind} · ${request.target}',
                  style: theme.textTheme.titleMedium,
                ),
                if (request.revision > 1) ...[
                  Chip(
                    label: Text('Revision ${request.revision}'),
                    visualDensity: VisualDensity.compact,
                  ),
                  if (request.earlier.isNotEmpty)
                    TextButton(
                      onPressed: () => setState(() => _showDiff = !_showDiff),
                      child: Text(_showDiff ? 'Hide changes' : 'Show changes'),
                    ),
                ],
                if (waitingOnAgent)
                  Chip(
                    label: const Text('Waiting for Agent'),
                    backgroundColor: theme.colorScheme.secondaryContainer,
                    labelStyle: TextStyle(
                      color: theme.colorScheme.onSecondaryContainer,
                    ),
                    visualDensity: VisualDensity.compact,
                  ),
              ],
            ),
            const SizedBox(height: 4),
            Wrap(
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                OoLinkLine([
                  if (widget.operationId == null)
                    (
                      'Operation ${OperationNames.of(request.operationId)}',
                      OoLinkTo.operation(request.operationId),
                    ),
                  (
                    'Agent ${request.agent}',
                    OoLinkTo.agent(
                      request.agent,
                      operation: request.operationId,
                    ),
                  ),
                  (
                    'Mission ${widget.board.handleOf(request.operationId, request.missionId)}',
                    OoLinkTo.mission(request.operationId, request.missionId),
                  ),
                ], style: DefaultTextStyle.of(context).style),
                const Text(' · '),
                OoTime(
                  request.expiresAt,
                  prefix: 'expires ',
                  style: DefaultTextStyle.of(context).style,
                ),
              ],
            ),
            if (_showDiff && request.earlier.isNotEmpty) ...[
              const SizedBox(height: 8),
              _RevisionDiff(previous: request.earlier.last, current: request),
            ],
            const SizedBox(height: 8),
            GreenInkReason(
              reason: request.reason,
              links: request.links,
              sources: widget.board.loadSourcePages(request.operationId),
              readAll: canDecide
                  ? () => widget.board.loadGreenInkDocument(
                      request.operationId,
                      request.id,
                    )
                  : null,
            ),
            if (request.options.isNotEmpty) ...[
              const SizedBox(height: 12),
              Text(
                'Options offered by the Agent (Agent\'s words):',
                style: theme.textTheme.labelMedium,
              ),
              const SizedBox(height: 4),
              RadioGroup<String>(
                groupValue: _selectedOption,
                onChanged: busy
                    ? (_) {}
                    : (value) => setState(() => _selectedOption = value),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    for (final option in request.options)
                      RadioListTile<String>(
                        value: option.id,
                        contentPadding: EdgeInsets.zero,
                        title: Text(
                          '${revealInvisible(option.title)} · ${revealInvisible(option.target)}',
                        ),
                        subtitle: option.detail.isEmpty
                            ? null
                            : Padding(
                                padding: const EdgeInsets.only(top: 4),
                                child: OoMarkdown(option.detail),
                              ),
                      ),
                  ],
                ),
              ),
            ],
            if (_formModel case final formModel?) ...[
              const SizedBox(height: 12),
              Text(
                'Form from the Agent (Agent\'s words):',
                style: theme.textTheme.labelMedium,
              ),
              const SizedBox(height: 4),
              OoFormView(
                key: ObjectKey(formModel),
                model: formModel,
                problems: _formProblems,
                enabled: !busy,
              ),
              if (_formProblem case final problem?)
                Padding(
                  padding: const EdgeInsets.only(top: 6),
                  child: Text(
                    problem,
                    style: TextStyle(color: theme.colorScheme.error),
                  ),
                ),
            ],
            if (request.thread.isNotEmpty) ...[
              const SizedBox(height: 12),
              Text('Thread', style: theme.textTheme.labelMedium),
              const SizedBox(height: 4),
              for (final entry in request.thread)
                Padding(
                  padding: const EdgeInsets.only(bottom: 6),
                  child: Container(
                    width: double.infinity,
                    padding: const EdgeInsets.all(10),
                    decoration: BoxDecoration(
                      border: Border.all(
                        color: theme.colorScheme.outlineVariant,
                      ),
                      borderRadius: BorderRadius.circular(8),
                    ),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Row(
                          children: [
                            Expanded(
                              child: Text(switch (entry.kind) {
                                'reply' =>
                                  'Agent ${request.agent} replied (Agent\'s words)',
                                'rework' => '${entry.by} sent back for rework',
                                _ => '${entry.by} asked',
                              }, style: theme.textTheme.labelMedium),
                            ),
                            OoTime(entry.at, style: theme.textTheme.bodySmall),
                          ],
                        ),
                        const SizedBox(height: 4),
                        if (entry.kind == 'reply')
                          OoMarkdown(entry.text)
                        else
                          SelectableText(revealInvisible(entry.text)),
                      ],
                    ),
                  ),
                ),
            ],
            if (canDecide || canAnswerQuestion) ...[
              const SizedBox(height: 8),
              Wrap(
                spacing: 8,
                runSpacing: 8,
                children: [
                  if (request.question) ...[
                    if (canAnswerQuestion)
                      FilledButton(
                        onPressed: busy
                            ? null
                            : () {
                                final (answers, ok) = _validateForm();
                                if (!ok || answers == null) return;
                                widget.onAnswerQuestion(answers);
                              },
                        child: const Text('Submit answers'),
                      ),
                    if (canDecide)
                      OutlinedButton(
                        onPressed: busy ? null : widget.onReject,
                        child: const Text('Reject…'),
                      ),
                  ] else if (canDecide) ...[
                    FilledButton(
                      onPressed:
                          busy ||
                              (request.options.isNotEmpty &&
                                  _selectedOption == null)
                          ? null
                          : () {
                              final (answers, ok) = _validateForm();
                              if (!ok) return;
                              widget.onApprove(_selectedOption, answers);
                            },
                      child: const Text('Approve…'),
                    ),
                    OutlinedButton(
                      onPressed: busy ? null : widget.onReject,
                      child: const Text('Reject…'),
                    ),
                    OutlinedButton(
                      onPressed: busy ? null : widget.onRework,
                      child: const Text('Rework…'),
                    ),
                    OutlinedButton(
                      onPressed: busy ? null : widget.onSay,
                      child: const Text('Talk it over…'),
                    ),
                  ],
                ],
              ),
            ],
          ],
        ),
      ),
    );
  }
}

class _RevisionDiff extends StatelessWidget {
  const _RevisionDiff({required this.previous, required this.current});

  final GreenInkRevision previous;
  final GreenInkRequestSummary current;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final sections = <(String, List<(String, String)>)>[
      if (previous.target != current.target)
        ('Target', diffLines(previous.target, current.target)),
      ('Reason', diffLines(previous.reason, current.reason)),
    ];
    return Container(
      width: double.infinity,
      padding: const EdgeInsets.all(10),
      decoration: BoxDecoration(
        border: Border.all(color: theme.colorScheme.outlineVariant),
        borderRadius: BorderRadius.circular(8),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(
            'Changes from revision ${previous.revision} to ${current.revision} (Agent\'s words)',
            style: theme.textTheme.labelMedium,
          ),
          const SizedBox(height: 6),
          for (final (heading, lines) in sections) ...[
            Text(heading, style: theme.textTheme.labelSmall),
            for (final (mark, line) in lines)
              Container(
                color: switch (mark) {
                  '-' => theme.colorScheme.errorContainer,
                  '+' => theme.colorScheme.tertiaryContainer,
                  _ => null,
                },
                padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 1),
                child: Text(
                  '$mark ${revealInvisible(line)}',
                  style: TextStyle(
                    fontFamily: 'monospace',
                    color: switch (mark) {
                      '-' => theme.colorScheme.onErrorContainer,
                      '+' => theme.colorScheme.onTertiaryContainer,
                      _ => null,
                    },
                  ),
                ),
              ),
            const SizedBox(height: 4),
          ],
        ],
      ),
    );
  }
}

class _PromptDialog extends StatefulWidget {
  const _PromptDialog({
    required this.title,
    required this.body,
    required this.label,
    required this.confirmLabel,
  });

  final String title;
  final String body;
  final String label;
  final String confirmLabel;

  @override
  State<_PromptDialog> createState() => _PromptDialogState();
}

class _PromptDialogState extends State<_PromptDialog> {
  final _controller = TextEditingController();
  String? _error;

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return AlertDialog(
      title: Text(widget.title),
      content: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(widget.body),
          const SizedBox(height: 12),
          TextField(
            controller: _controller,
            minLines: 2,
            maxLines: 5,
            decoration: InputDecoration(
              labelText: widget.label,
              errorText: _error,
            ),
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
            final text = _controller.text.trim();
            if (text.isEmpty) {
              setState(() => _error = 'Enter a message first.');
              return;
            }
            Navigator.of(context).pop(text);
          },
          child: Text(widget.confirmLabel),
        ),
      ],
    );
  }
}

/// Asks the signer to confirm: an approval with its lifetime and an optional note, or a
/// refusal with an optional reason.
class _DecisionDialog extends StatefulWidget {
  const _DecisionDialog({
    required this.request,
    required this.approve,
    this.option,
  });

  final GreenInkRequestSummary request;
  final bool approve;
  final String? option;

  @override
  State<_DecisionDialog> createState() => _DecisionDialogState();
}

class _DecisionDialogState extends State<_DecisionDialog> {
  final _note = TextEditingController();
  int _lifetime = approvalLifetimes[1].$2;

  @override
  void dispose() {
    _note.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final request = widget.request;
    final approve = widget.approve;
    final chosen = widget.option == null
        ? null
        : request.options.where((opt) => opt.id == widget.option).firstOrNull;
    final targetText = chosen == null
        ? request.target
        : '${chosen.title} (${chosen.target})';
    return AlertDialog(
      title: Text(approve ? 'Sign in green ink?' : 'Reject this step?'),
      content: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            '${approve ? 'Let' : 'Refuse'} ${request.agent} '
            '${request.kind} $targetText in Mission ${request.missionId}.',
          ),
          const SizedBox(height: 12),
          if (approve)
            DropdownButtonFormField<int>(
              initialValue: _lifetime,
              decoration: const InputDecoration(labelText: 'Approval lasts'),
              items: [
                for (final (label, seconds) in approvalLifetimes)
                  DropdownMenuItem(value: seconds, child: Text(label)),
              ],
              onChanged: (seconds) =>
                  setState(() => _lifetime = seconds ?? _lifetime),
            ),
          TextField(
            controller: _note,
            decoration: InputDecoration(
              labelText: approve
                  ? 'Note for the Agent (optional)'
                  : 'Reason for the Agent (optional)',
            ),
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
            final note = _note.text.trim();
            Navigator.of(context).pop<_Decision>((
              lifetime: _lifetime,
              note: note.isEmpty ? null : note,
            ));
          },
          child: Text(approve ? 'Approve' : 'Reject'),
        ),
      ],
    );
  }
}

/// An Operation's class authorisations, with a way to revoke the live ones. Needs
/// `approval.class`.
///
/// The [route] (page `green_ink`) names the Operation.
class ClassAuthorizationsPage extends StatefulWidget {
  const ClassAuthorizationsPage({
    required this.board,
    required this.route,
    required this.onRoute,
    super.key,
  });

  final MissionBoard board;
  final OoRoute route;
  final ValueChanged<OoRoute> onRoute;

  @override
  State<ClassAuthorizationsPage> createState() =>
      _ClassAuthorizationsPageState();
}

class _ClassAuthorizationsPageState extends State<ClassAuthorizationsPage> {
  Future<_Read<ClassAuthorizationSummary>>? _records;
  bool _revoking = false;

  OoScope get _scope =>
      OoScope(widget.route, widget.board.classAuthorizationOperations);

  @override
  void initState() {
    super.initState();
    _reload();
  }

  @override
  void didUpdateWidget(ClassAuthorizationsPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.route['operation_id'] != widget.route['operation_id']) {
      _reload();
    }
  }

  void _reload() {
    final shown = _scope.shown;
    setState(() {
      _records = shown.isEmpty
          ? null
          : readEach(shown, widget.board.loadClassAuthorizations, const []);
    });
  }

  Future<void> _revoke(
    String operationId,
    ClassAuthorizationSummary record,
  ) async {
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('Revoke class authorisation?'),
        content: Text(
          'Requests to ${record.kinds.join(', ')} ${record.targetPattern} will '
          'wait for green ink again.',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(context).pop(false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(context).pop(true),
            child: const Text('Revoke'),
          ),
        ],
      ),
    );
    if (confirmed != true || !mounted) return;
    setState(() => _revoking = true);
    try {
      await widget.board.revokeClassAuthorization(
        operationId: operationId,
        id: record.id,
      );
      if (mounted) _reload();
    } on Object catch (error) {
      if (mounted) {
        ScaffoldMessenger.of(context)
            .showSnackBar(SnackBar(content: Text(error.toString())));
      }
    } finally {
      if (mounted) setState(() => _revoking = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final operations = widget.board.classAuthorizationOperations;
    final scope = _scope;
    final operationId = scope.operation;
    if (operations.isEmpty) {
      return const Center(
        child: Text('No Operations grant approval.class to this account.'),
      );
    }
    final picker = OoOperationPicker(scope: scope, onRoute: widget.onRoute);
    final filters = OoFilterBar(
      route: widget.route,
      onRoute: widget.onRoute,
      padding: const EdgeInsets.only(top: 8),
    );
    if (scope.unreadable) {
      return Padding(
        padding: const EdgeInsets.all(24),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            picker,
            filters,
            Expanded(
              child: Center(
                child: Text(
                  'Operation ${OperationNames.of('${widget.route['operation_id']}')} does not grant '
                  'approval.class to this account.',
                ),
              ),
            ),
          ],
        ),
      );
    }
    return Padding(
      padding: const EdgeInsets.all(24),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          picker,
          filters,
          const SizedBox(height: 16),
          Text(
            'Standing approvals: a matching request is signed without asking.',
            style: Theme.of(context).textTheme.titleMedium,
          ),
          const SizedBox(height: 8),
          Expanded(
            child: FutureBuilder<_Read<ClassAuthorizationSummary>>(
              future: _records,
              builder: (context, snapshot) {
                if (snapshot.hasError) {
                  return Center(child: Text(snapshot.error.toString()));
                }
                if (!snapshot.hasData) {
                  return const Center(child: CircularProgressIndicator());
                }
                final read = snapshot.data!;
                final several = scope.shown.length > 1;
                if (read.rows.isEmpty && read.failed.isNotEmpty && !several) {
                  return Center(child: Text(read.failed.values.single));
                }
                if (read.rows.isEmpty && read.failed.isEmpty) {
                  return Center(
                    child: Text(
                      operationId == null
                          ? 'No class authorisations in an Operation you may '
                                'manage them in. A class authorisation signs a kind '
                                'of step in advance.'
                          : 'No class authorisations in this Operation. A class '
                                'authorisation signs a kind of step in advance.',
                      textAlign: TextAlign.center,
                    ),
                  );
                }
                final now = _now();
                return ListView(
                  children: [
                    if (read.failed.isNotEmpty)
                      OoReadFailures(failed: read.failed, several: several),
                    for (final (from, record) in read.rows)
                      ListTile(
                        title: Text(
                          '${record.kinds.join(', ')} · ${record.targetPattern}',
                        ),
                        subtitle: Text(
                          [
                            if (operationId == null) 'Operation $from',
                            if (record.agents.isNotEmpty)
                              'Agents ${record.agents.join(', ')}',
                            if (record.roles.isNotEmpty)
                              'roles ${record.roles.join(', ')}',
                            '${record.clearanceMin} and above',
                            record.maxUses == null
                                ? '${record.uses} uses'
                                : '${record.uses}/${record.maxUses} uses',
                            'expires ${ooRelativeTime(record.expiresAt)}',
                            'signed by ${record.signer}',
                          ].join(' · '),
                        ),
                        trailing: record.status(now) == 'live'
                            ? TextButton(
                                onPressed: _revoking || widget.board.demo
                                    ? null
                                    : () => _revoke(from, record),
                                child: const Text('Revoke'),
                              )
                            : Chip(
                                label: Text(record.status(now).toUpperCase()),
                              ),
                      ),
                  ],
                );
              },
            ),
          ),
        ],
      ),
    );
  }
}
