import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:outer_office/assistant/live_report.dart';
import 'package:outer_office/forms/form_host.dart'
    show flutterMaterialLocalizations;

/// A gateway that answers a live report and its feeds from what a test sets.
class FakeReports implements LiveReports {
  FakeReports(this.report);

  LiveReport report;

  /// What each feed answers now, by name.
  final answers = <String, FeedRead>{};

  /// Every feed read, in order, and every report opened.
  final reads = <String>[];
  final opened = <String>[];
  final allowed = <String>[];

  @override
  Future<LiveReport> liveReport(String id) async {
    opened.add(id);
    return report;
  }

  @override
  Future<FeedRead> readFeed(String id, String name) async {
    reads.add(name);
    return answers[name] ?? const FeedRefused(404, 'not found');
  }

  @override
  Future<void> allowFeeds(String id) async {
    allowed.add(id);
    answers.updateAll(
      (name, answer) => answer is FeedRefused && answer.needsAllowing
          ? const FeedData(<String, Object?>{'running': 1}, 1)
          : answer,
    );
  }
}

const _refresh = Duration(seconds: 30);

/// A surface whose text reads feed `status` through a pure catalog function.
Map<String, Object?> statusSurface() => {
  'messages': [
    {
      'version': '1.0',
      'createSurface': {
        'surfaceId': 'live',
        'catalogId': 'dev.coqui.ai6/views/1.0',
      },
    },
    {
      'version': '1.0',
      'updateComponents': {
        'surfaceId': 'live',
        'components': [
          {
            'id': 'root',
            'component': 'Ai6View',
            'title': 'Station load',
            'children': ['b0'],
          },
          {
            'id': 'b0',
            'component': 'Ai6Text',
            'markdown': {
              '@call': 'formatString',
              'args': {'value': r'Running: ${/feeds/status/running}'},
            },
          },
        ],
      },
    },
  ],
};

LiveReport report({Object? view, bool allowFeeds = false, String? sharedBy}) =>
    LiveReport(
      id: 'page-1',
      title: 'Station load',
      view: view ?? statusSurface(),
      feeds: const [LiveFeed('status', '/feeds/status')],
      refresh: _refresh,
      allowFeeds: allowFeeds,
      sharedBy: sharedBy,
    );

Future<void> open(WidgetTester tester, FakeReports reports) async {
  tester.view.physicalSize = const Size(800, 900);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  await tester.pumpWidget(
    MaterialApp(
      localizationsDelegates: const [flutterMaterialLocalizations],
      home: Scaffold(
        body: SingleChildScrollView(
          child: LiveReportView(id: 'page-1', reports: reports),
        ),
      ),
    ),
  );
  await tester.pumpAndSettle();
}

void main() {
  testWidgets(
    'a live report draws its feed and redraws when the data changes',
    (tester) async {
      final reports = FakeReports(
        report(),
      )..answers['status'] = const FeedData(<String, Object?>{'running': 3}, 1);
      await open(tester, reports);
      expect(find.text('Station load'), findsOneWidget);
      expect(find.text('Running: 3'), findsOneWidget);

      // The feed's data changes; the next refresh draws it with no new surface and no turn.
      reports.answers['status'] = const FeedData(<String, Object?>{
        'running': 5,
      }, 2);
      await tester.pump(_refresh);
      await tester.pumpAndSettle();
      expect(find.text('Running: 5'), findsOneWidget);
      expect(find.text('Running: 3'), findsNothing);
      expect(reports.opened, ['page-1'], reason: 'the surface is fetched once');
      expect(reports.reads, ['status', 'status']);

      // Closing it stops the reads.
      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pump(_refresh * 3);
      expect(reports.reads, hasLength(2));
    },
  );

  testWidgets('a feed the person may not read shows its refusal and no data', (
    tester,
  ) async {
    final reports = FakeReports(report())
      ..answers['status'] = const FeedData(<String, Object?>{'running': 3}, 1);
    await open(tester, reports);
    expect(find.text('Running: 3'), findsOneWidget);

    // Their permission is gone: the earlier answer does not stay on the screen.
    reports.answers['status'] = const FeedRefused(
      403,
      'not allowed to read this',
    );
    await tester.pump(_refresh);
    await tester.pumpAndSettle();
    expect(find.text('Running: 3'), findsNothing);
    expect(find.byKey(const ValueKey('live-refused-status')), findsOneWidget);
    expect(find.text('status: not allowed to read this'), findsOneWidget);
  });

  testWidgets(
    'a report someone shared asks before its feeds read as the person',
    (tester) async {
      final reports =
          FakeReports(report(allowFeeds: true, sharedBy: 'operator-007'))
            ..answers['status'] = const FeedRefused(
              403,
              'this page reads your data',
              needsAllowing: true,
            );
      await open(tester, reports);
      expect(find.byKey(const ValueKey('live-allow')), findsOneWidget);
      expect(find.textContaining('operator-007'), findsOneWidget);
      expect(find.text('Running: 1'), findsNothing);

      await tester.tap(find.text('Allow its feeds'));
      await tester.pumpAndSettle();
      expect(reports.allowed, ['page-1']);
      expect(find.byKey(const ValueKey('live-allow')), findsNothing);
      expect(find.text('Running: 1'), findsOneWidget);
    },
  );

  testWidgets('a part that cannot draw its data says so and the rest draws', (
    tester,
  ) async {
    final view = statusSurface();
    final components =
        ((view['messages']! as List)[1]
                as Map)['updateComponents']['components']
            as List;
    (components[0] as Map)['children'] = ['b0', 't0'];
    components.add({
      'id': 't0',
      'component': 'Ai6Table',
      'columns': {'@path': '/feeds/status/columns'},
      'rows': {'@path': '/feeds/status/rows'},
    });
    final reports = FakeReports(report(view: view))
      ..answers['status'] = const FeedData(<String, Object?>{'running': 3}, 1);
    await open(tester, reports);
    expect(find.text('Running: 3'), findsOneWidget);
    expect(
      find.byKey(const ValueKey('live-undrawn-t0')),
      findsOneWidget,
      reason: 'a table with no columns is not an error screen',
    );
  });

  testWidgets('a surface that asks the renderer to call out is refused', (
    tester,
  ) async {
    final view = statusSurface();
    (view['messages']! as List).add({
      'version': '1.0',
      'callRendererFunction': {'name': 'openUrl'},
    });
    final reports = FakeReports(report(view: view));
    await open(tester, reports);
    expect(find.text('View refused'), findsOneWidget);
  });

  testWidgets('a report the gateway will not open says so', (tester) async {
    final reports = _Refusing();
    await open(tester, reports);
    expect(find.byKey(const ValueKey('live-failed')), findsOneWidget);
  });
}

class _Refusing extends FakeReports {
  _Refusing() : super(report());

  @override
  Future<LiveReport> liveReport(String id) => throw StateError('404');
}
