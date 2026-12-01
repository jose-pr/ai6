import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:outer_office/main.dart';
import 'package:outer_office/shell/mission_detail.dart';
import 'package:outer_office/shell/missions_board.dart' show MissionGroup;
import 'package:outer_office/shell/oo_shell.dart' show OoPage;
import 'package:outer_office/theme/oo_theme.dart';

import 'routes_test.dart' show browserBackTo, locations;

MissionBoard _demo() => MissionBoard(
  apiOrigin: Uri.parse('https://oo.example'),
  demo: true,
  pollInterval: null,
);

Future<List<MethodCall>> _open(WidgetTester tester, String location) async {
  tester.view
    ..physicalSize = const Size(1400, 1000)
    ..devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  tester.binding.platformDispatcher.defaultRouteNameTestValue = location;
  addTearDown(tester.binding.platformDispatcher.clearDefaultRouteNameTestValue);
  final reported = <MethodCall>[];
  tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
    SystemChannels.navigation,
    (call) async {
      reported.add(call);
      return null;
    },
  );
  addTearDown(
    () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
      SystemChannels.navigation,
      null,
    ),
  );
  final board = _demo();
  addTearDown(board.dispose);
  await tester.pumpWidget(OuterOfficeApp(board: board, desktopWindows: false));
  await tester.pumpAndSettle();
  return reported;
}

String _shown(WidgetTester tester) {
  final bar = tester.widget<TabBar>(find.byType(TabBar).first);
  return (bar.tabs[bar.controller!.index] as Tab).text!;
}

MissionRunSummary _run(
  int number, {
  String status = 'ended',
  String? state,
  int? changes,
  String? branch,
  String? report,
  RunVerdictSummary? verdict,
}) => MissionRunSummary(
  number: number,
  runId: 'run-$number',
  station: 'hq',
  status: status,
  state: state,
  changes: changes,
  checkpointBranch: branch,
  finalReport: report,
  verdict: verdict,
);

Future<void> _runs(
  WidgetTester tester,
  List<MissionRunSummary> attempts,
) async {
  tester.view
    ..physicalSize = const Size(900, 1600)
    ..devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  final board = _demo();
  addTearDown(board.dispose);
  await tester.pumpWidget(
    OoMaterialApp(
      themeId: 'light',
      backdrop: false,
      title: 'test',
      home: Scaffold(
        body: MissionRunsTab(
          board: board,
          mission: const MissionGroup(
            operationId: 'G',
            missionId: 'm1',
            runs: [],
          ),
          attempts: attempts,
          pages: const [OoPage.missions],
          onRoute: (_) {},
          onOpenRun: (_) {},
        ),
      ),
    ),
  );
  await tester.pumpAndSettle();
}

void main() {
  const tabs = {
    'brief': 'Brief',
    'runs': 'Runs',
    'review': 'Review',
    'issues': 'Linked issues',
  };
  for (final MapEntry(:key, :value) in tabs.entries) {
    testWidgets('the $key tab of a Mission deep-links', (tester) async {
      await _open(
        tester,
        '/missions?operation_id=G&mission_id=mission-007&tab=$key',
      );
      expect(_shown(tester), value);
    });
  }

  testWidgets('a tab pick is a history entry of its own and Back returns', (
    tester,
  ) async {
    final reported = await _open(
      tester,
      '/missions?operation_id=G&mission_id=mission-007',
    );
    expect(_shown(tester), 'Brief');
    await tester.tap(find.widgetWithText(Tab, 'Runs'));
    await tester.pumpAndSettle();
    expect(locations(reported).last, (
      '/missions?operation_id=G&mission_id=mission-007&tab=runs',
      false,
    ));
    await browserBackTo(
      tester,
      '/missions?operation_id=G&mission_id=mission-007',
    );
    expect(_shown(tester), 'Brief');
  });

  test(
    'a Run says how many changes it made, and a missing report is not zero',
    () {
      String label(Object? changes) => MissionRunSummary.fromJson({
        'number': 1,
        'run_id': 'run-1',
        'station': 'hq',
        'status': 'ended',
        'changes': changes,
      }).changesLabel;
      expect(label(0), 'no changes made');
      expect(label(null), 'no result recorded');
      expect(label(1), '1 file changed');
      expect(label(4), '4 files changed');
    },
  );

  test(
    'done is never "succeeded": it is verified only by a confirming verdict',
    () {
      expect(_run(1, state: 'done').outcomeLabel, 'done (not verified)');
      expect(
        _run(
          1,
          state: 'done',
          verdict: const RunVerdictSummary(verdict: 'confirmed', by: 'ana'),
        ).outcomeLabel,
        'done (verified)',
      );
      expect(
        _run(
          1,
          state: 'done',
          verdict: const RunVerdictSummary(verdict: 'disputed', by: 'ana'),
        ).outcomeLabel,
        'done (not verified)',
      );
      expect(_run(1, state: 'failed').outcomeLabel, 'failed');
    },
  );

  test('the label reads the wire: state and a confirming verdict come from the '
      'Run record', () {
    Map<String, Object?> wire(Object? verdict) => {
      'number': 1,
      'run_id': 'run-1',
      'station': 'hq',
      'status': 'ended',
      'state': 'done',
      'changes': 2,
      'verdict': ?verdict,
    };
    expect(
      MissionRunSummary.fromJson(wire(null)).outcomeLabel,
      'done (not verified)',
    );
    expect(
      MissionRunSummary.fromJson(
        wire({'verdict': 'confirmed', 'by': 'ana', 'at': 1.0}),
      ).outcomeLabel,
      'done (verified)',
    );
  });

  testWidgets('a Run a person confirmed reads "done (verified)" on its card, '
      'one nobody checked reads "done (not verified)"', (tester) async {
    await _runs(tester, [
      _run(
        1,
        state: 'done',
        changes: 2,
        verdict: const RunVerdictSummary(verdict: 'confirmed', by: 'ana'),
      ),
      _run(2, state: 'done', changes: 2),
    ]);
    expect(
      find.descendant(
        of: find.byKey(const ValueKey('run-card-1')),
        matching: find.text('done (verified) · 2 files changed'),
      ),
      findsOneWidget,
    );
    expect(
      find.descendant(
        of: find.byKey(const ValueKey('run-card-2')),
        matching: find.text('done (not verified) · 2 files changed'),
      ),
      findsOneWidget,
    );
  });

  testWidgets('a Mission retried once shows Run 1\'s report and branch beside '
      'Run 2\'s, newest first', (tester) async {
    await _runs(tester, [
      _run(
        1,
        state: 'failed',
        changes: 0,
        branch: 'work-1',
        report: 'It could not build.',
      ),
      _run(
        2,
        state: 'done',
        changes: 3,
        branch: 'work-2',
        report: 'It builds now.',
      ),
    ]);
    expect(find.text('Checkpointed to branch work-1'), findsOneWidget);
    expect(find.text('Checkpointed to branch work-2'), findsOneWidget);
    expect(find.textContaining('It could not build.'), findsOneWidget);
    expect(find.textContaining('It builds now.'), findsOneWidget);
    expect(
      tester.getTopLeft(find.byKey(const ValueKey('run-card-2'))).dy,
      lessThan(tester.getTopLeft(find.byKey(const ValueKey('run-card-1'))).dy),
    );
    expect(
      find.descendant(
        of: find.byKey(const ValueKey('run-card-1')),
        matching: find.text('failed · no changes made'),
      ),
      findsOneWidget,
    );
    expect(
      find.descendant(
        of: find.byKey(const ValueKey('run-card-2')),
        matching: find.text('done (not verified) · 3 files changed'),
      ),
      findsOneWidget,
    );
  });

  testWidgets('a Run with changes = 0 says no changes made and one with none '
      'recorded says no result recorded', (tester) async {
    await _runs(tester, [_run(1, changes: 0), _run(2)]);
    expect(find.text('no changes made'), findsOneWidget);
    expect(find.text('no result recorded'), findsOneWidget);
  });
}
