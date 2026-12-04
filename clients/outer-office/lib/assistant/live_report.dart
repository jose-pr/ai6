import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../held/held_briefs_page.dart' show revealInvisible;
import '../theme/oo_tokens.dart';
import 'assistant_view.dart';

/// One feed a live report reads: its name, and where its answer goes in the surface's data
/// model, a JSON pointer such as `/feeds/missions`.
class LiveFeed {
  const LiveFeed(this.name, this.path);

  final String name;
  final String path;
}

/// A live report as the gateway sends it (`GET /v1/user/pages/{id}/surface`): an A2UI v1.0
/// surface bound to read-only feeds, and what the app needs to keep it current.
class LiveReport {
  const LiveReport({
    required this.id,
    required this.title,
    required this.view,
    required this.feeds,
    required this.refresh,
    this.allowFeeds = false,
    this.sharedBy,
  });

  factory LiveReport.fromJson(Map<String, Object?> json) => LiveReport(
    id: json['id'] as String? ?? '',
    title: json['title'] as String? ?? '',
    view: json['view'],
    feeds: [
      for (final feed in (json['feeds'] as List?) ?? const [])
        LiveFeed((feed as Map)['name'] as String, feed['path'] as String),
    ],
    refresh: Duration(
      seconds: ((json['refresh_seconds'] as num?)?.toInt() ?? 30).clamp(
        1,
        86400,
      ),
    ),
    allowFeeds: json['allow_feeds'] == true,
    sharedBy: json['shared_by'] as String?,
  );

  final String id;
  final String title;

  /// The surface, `{"messages": [...]}`, as `show` takes it.
  final Object? view;
  final List<LiveFeed> feeds;

  /// How often the feeds are read while the report is open.
  final Duration refresh;

  /// Whether the person still has to allow the feeds, which read as them, because the report is
  /// someone else's.
  final bool allowFeeds;
  final String? sharedBy;
}

/// What reading a feed came to.
sealed class FeedRead {
  const FeedRead();
}

/// The feed's answer, read as the person, at Unix seconds [at].
class FeedData extends FeedRead {
  const FeedData(this.data, this.at);

  final Object? data;
  final double at;
}

/// The gateway's refusal: [status] and its [reason]. With [needsAllowing] it is lifted by the
/// person allowing the report's feeds.
class FeedRefused extends FeedRead {
  const FeedRefused(this.status, this.reason, {this.needsAllowing = false});

  final int status;
  final String reason;
  final bool needsAllowing;
}

/// What the app asks of Universal Exports to draw a live report. The report's feeds are read by
/// the gateway as the person, so a read they may not make is refused here.
abstract interface class LiveReports {
  /// The surface of live report [id] and the feeds it reads.
  Future<LiveReport> liveReport(String id);

  /// Reads feed [name] of live report [id]. Never throws for a refusal: it is an answer.
  Future<FeedRead> readFeed(String id, String name);

  /// Lets the feeds of report [id] read the person's data.
  Future<void> allowFeeds(String id);
}

/// A live report's page: its title over [LiveReportView].
class LiveReportPage extends StatelessWidget {
  const LiveReportPage({
    required this.id,
    required this.title,
    required this.reports,
    this.limits = const ViewLimits(),
    this.onOpen,
    super.key,
  });

  final String id;
  final String title;
  final LiveReports reports;
  final ViewLimits limits;
  final void Function(String link)? onOpen;

  @override
  Widget build(BuildContext context) => Scaffold(
    appBar: AppBar(title: Text(revealInvisible(title))),
    body: SingleChildScrollView(
      padding: const EdgeInsets.all(16),
      child: LiveReportView(
        id: id,
        reports: reports,
        limits: limits,
        onOpen: onOpen,
      ),
    ),
  );
}

/// A live report: its surface drawn natively, its data model written from the feeds' answers
/// when it opens and every refresh after, with no model turn and no script. Only the catalog's
/// own pure functions run on the data. A feed the person may not read shows the gateway's
/// refusal and no data.
class LiveReportView extends StatefulWidget {
  const LiveReportView({
    required this.id,
    required this.reports,
    this.limits = const ViewLimits(),
    this.onOpen,
    super.key,
  });

  final String id;
  final LiveReports reports;
  final ViewLimits limits;
  final void Function(String link)? onOpen;

  @override
  State<LiveReportView> createState() => _LiveReportViewState();
}

class _LiveReportViewState extends State<LiveReportView> {
  LiveReport? _report;
  Object? _failed;
  AssistantView? _view;
  Timer? _timer;
  bool _reading = false;
  bool _gone = false;

  /// Whether the person has allowed the feeds in this opening.
  bool _allowed = false;

  /// Each feed's last answer, kept to write again into a surface that is compiled anew.
  final _data = <String, Object?>{};
  final _refused = <String, FeedRefused>{};

  @override
  void initState() {
    super.initState();
    unawaited(_open());
  }

  @override
  void dispose() {
    _gone = true;
    _timer?.cancel();
    super.dispose();
  }

  Future<void> _open() async {
    try {
      final report = await widget.reports.liveReport(widget.id);
      if (_gone) return;
      setState(() => _report = report);
      _timer = Timer.periodic(report.refresh, (_) => unawaited(_refresh()));
      await _refresh();
    } on Object catch (error) {
      if (!_gone) setState(() => _failed = error);
    }
  }

  Future<void> _refresh() async {
    final report = _report;
    if (report == null || _reading) return;
    _reading = true;
    try {
      for (final feed in report.feeds) {
        final FeedRead answer;
        try {
          answer = await widget.reports.readFeed(widget.id, feed.name);
        } on Object {
          if (_gone) return;
          _refused[feed.name] = const FeedRefused(0, 'The read failed.');
          _data.remove(feed.name);
          _write(feed, null);
          continue;
        }
        if (_gone) return;
        switch (answer) {
          case FeedData(:final data):
            _refused.remove(feed.name);
            _data[feed.name] = data;
            _write(feed, data);
          case FeedRefused():
            // A refused read leaves no earlier answer on the screen.
            _refused[feed.name] = answer;
            _data.remove(feed.name);
            _write(feed, null);
        }
      }
      if (!_gone) setState(() {});
    } finally {
      _reading = false;
    }
  }

  void _write(LiveFeed feed, Object? data) {
    try {
      _view?.setData(feed.path, data);
    } on Object {
      // A surface that cannot hold the answer shows what it can; the refusal list stays true.
    }
  }

  void _compiled(AssistantView? view) {
    _view = view;
    final report = _report;
    if (view == null || report == null) return;
    for (final feed in report.feeds) {
      if (_data.containsKey(feed.name)) _write(feed, _data[feed.name]);
    }
  }

  Future<void> _allow() async {
    try {
      await widget.reports.allowFeeds(widget.id);
    } on Object catch (error) {
      if (!_gone) setState(() => _failed = error);
      return;
    }
    if (_gone) return;
    setState(() {
      _allowed = true;
      _refused.clear();
    });
    await _refresh();
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final tokens = OoTokens.of(context);
    final report = _report;
    if (_failed != null && report == null) {
      return Text(
        'This report could not be opened.',
        key: const ValueKey('live-failed'),
        style: theme.textTheme.bodyMedium,
      );
    }
    if (report == null) {
      return const Center(child: CircularProgressIndicator());
    }
    final needsAllowing =
        (report.allowFeeds && !_allowed) ||
        _refused.values.any((refused) => refused.needsAllowing);
    final stopped = {
      for (final entry in _refused.entries)
        if (!entry.value.needsAllowing) entry.key: entry.value,
    };
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: 8,
      children: [
        if (needsAllowing)
          Card(
            key: const ValueKey('live-allow'),
            margin: EdgeInsets.zero,
            child: Padding(
              padding: const EdgeInsets.all(12),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                spacing: 8,
                children: [
                  Text(
                    'This report reads your data as you'
                    '${report.sharedBy == null ? '' : ', and ${revealInvisible(report.sharedBy!)} made it'}: '
                    '${report.feeds.map((feed) => feed.name).join(', ')}.',
                    style: theme.textTheme.bodyMedium,
                  ),
                  FilledButton(
                    onPressed: () => unawaited(_allow()),
                    child: const Text('Allow its feeds'),
                  ),
                ],
              ),
            ),
          ),
        for (final entry in stopped.entries)
          Text(
            '${revealInvisible(entry.key)}: ${revealInvisible(entry.value.reason)}',
            key: ValueKey('live-refused-${entry.key}'),
            style: theme.textTheme.bodyMedium?.copyWith(
              color: theme.colorScheme.error,
            ),
          ),
        AssistantViewCard(
          json: report.view,
          limits: widget.limits,
          onOpen: widget.onOpen,
          onCompiled: _compiled,
          live: true,
        ),
        Text(
          'Read as you, every ${report.refresh.inSeconds} s while it is open. '
          'Nothing in it runs.',
          style: theme.textTheme.bodySmall?.copyWith(color: tokens.muted),
        ),
      ],
    );
  }
}
