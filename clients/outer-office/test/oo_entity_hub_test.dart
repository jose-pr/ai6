import 'dart:convert';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:outer_office/routes/oo_route.dart';
import 'package:outer_office/shell/oo_shell.dart' show OoPage;
import 'package:outer_office/widgets/oo_entity_hub.dart';

import 'routes_test.dart' show browserBackTo, locations, openAt;

Future<void> _show(WidgetTester tester, Widget body, double width) async {
  tester.view
    ..physicalSize = Size(width, 900)
    ..devicePixelRatio = 1;
  addTearDown(tester.view.reset);
  await tester.pumpWidget(MaterialApp(home: Scaffold(body: body)));
  await tester.pumpAndSettle();
}

void main() {
  test(
    'the tabs the app reads for each hub are the fixture the gateway reads',
    () {
      final fixture = jsonDecode(
        File('test/fixtures/assistant_routes.json').readAsStringSync(),
      ) as Map;
      final hubs = (fixture['hub_tabs']! as Map).cast<String, List<dynamic>>();
      expect(hubs, isNotEmpty);
      for (final MapEntry(:key, :value) in hubs.entries) {
        final page = OoPage.values.firstWhere((page) => page.id == key);
        expect(routeWords(page, 'tab'), value.cast<String>(), reason: key);
      }
    },
  );

  testWidgets(
    'the header names the entity and its ID is a chip that copies it',
    (tester) async {
      final copied = <String>[];
      tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        SystemChannels.platform,
        (call) async {
          if (call.method == 'Clipboard.setData') {
            copied.add((call.arguments as Map)['text'] as String);
          }
          return null;
        },
      );
      addTearDown(
        () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
          SystemChannels.platform,
          null,
        ),
      );
      var opened = 0;
      await _show(
        tester,
        OoEntityHeader(
          breadcrumb: [
            OoCrumb('Stations', onTap: () => opened++),
            const OoCrumb('hq'),
          ],
          title: 'Station hq',
          id: 'hq',
          chips: const [Chip(label: Text('Online'))],
          actions: const [Text('Quick action')],
        ),
        1400,
      );
      expect(find.text('Station hq'), findsOneWidget);
      expect(find.text('Online'), findsOneWidget);
      expect(find.text('Quick action'), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('crumb-Stations')));
      expect(opened, 1);
      await tester.tap(find.byKey(const ValueKey('hub-id')));
      await tester.pump();
      expect(copied, ['hq']);
    },
  );

  testWidgets('a picked tab is reported by its word, and the route chooses the '
      'tab shown', (tester) async {
    final picked = <String>[];
    Widget hub(String? selected) => OoHubTabs(
      selected: selected,
      onSelect: picked.add,
      tabs: const [
        OoHubTab('overview', 'Overview', Text('overview body')),
        OoHubTab('theaters', 'Theaters', Text('theaters body')),
      ],
    );
    await _show(tester, hub(null), 1400);
    expect(find.text('overview body'), findsOneWidget);
    await tester.tap(find.text('Theaters'));
    await tester.pumpAndSettle();
    expect(picked, ['theaters']);
    await _show(tester, hub('theaters'), 1400);
    expect(find.text('theaters body'), findsOneWidget);
    await _show(tester, hub('gone'), 1400);
    expect(
      find.text('overview body'),
      findsOneWidget,
      reason: 'a word that is no tab shows the first',
    );
  });

  testWidgets(
    'a tab change of a hub is a new history entry and Back returns to '
    'the tab before',
    (tester) async {
      final reported = await openAt(
        tester,
        '/stations?station_id=station-control-01',
      );
      expect(find.text('Theater local'), findsWidgets);
      await tester.tap(find.widgetWithText(Tab, 'Theaters'));
      await tester.pumpAndSettle();
      expect(locations(reported).last, (
        '/stations?station_id=station-control-01&tab=theaters',
        false,
      ), reason: 'a pick of a tab pushes');
      await browserBackTo(tester, '/stations?station_id=station-control-01');
      expect(find.widgetWithText(Tab, 'Overview'), findsOneWidget);
      expect(
        tester.widget<TabBar>(find.byType(TabBar)).controller!.index,
        0,
        reason: 'Back lands on the first tab again',
      );
    },
  );

  testWidgets('a filter of a page that is no hub still replaces the entry', (
    tester,
  ) async {
    final reported = await openAt(
      tester,
      '/missions?operation_id=G&state=failed',
    );
    await tester.tap(
      find.descendant(
        of: find.byKey(const ValueKey('filter-operation_id')),
        matching: find.byTooltip('Remove this filter'),
      ),
    );
    await tester.pumpAndSettle();
    expect(locations(reported).last, ('/missions?state=failed', true));
  });

  testWidgets('at 1400 px the list and the hub stand side by side', (
    tester,
  ) async {
    await _show(
      tester,
      const OoMasterDetail(list: Text('the list'), detail: Text('the hub')),
      1400,
    );
    expect(find.text('the list'), findsOneWidget);
    expect(find.text('the hub'), findsOneWidget);
  });

  testWidgets('at 800 px the hub replaces the list, and the list shows without '
      'a pick', (tester) async {
    await _show(
      tester,
      const OoMasterDetail(list: Text('the list'), detail: Text('the hub')),
      800,
    );
    expect(find.text('the hub'), findsOneWidget);
    expect(find.text('the list'), findsNothing);
    await _show(
      tester,
      const OoMasterDetail(list: Text('the list'), detail: null),
      800,
    );
    expect(find.text('the list'), findsOneWidget);
    await _show(
      tester,
      const OoMasterDetail(
        list: Text('the list'),
        detail: null,
        placeholder: 'Pick a Station.',
      ),
      1400,
    );
    expect(find.text('the list'), findsOneWidget);
    expect(find.text('Pick a Station.'), findsOneWidget);
  });
}
