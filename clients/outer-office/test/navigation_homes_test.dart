import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:outer_office/routes/oo_record_home.dart';
import 'package:outer_office/routes/oo_route.dart';
import 'package:outer_office/routes/oo_router.dart';
import 'package:outer_office/shell/oo_shell.dart';

import 'rail_test.dart' show demoOpenAt;

void main() {
  const destinations = {
    'operation': '/operations?operation_id=sample&tab=configuration',
    'agent': '/agents?tab=configuration&agent=sample',
    'role': '/agents?section=role_configuration&key=sample',
    'cover': '/system_settings?section=covers&key=sample',
    'review': '/system_settings?section=reviews&key=sample',
    'assistant': '/system_settings?section=assistant&key=sample',
    'roster': '/system_settings?section=roster&key=sample',
    'charge': '/system_settings?section=charges&key=sample',
    'theater': '/theaters?section=configuration&key=sample',
    'loadout': '/loadouts?section=configuration&key=sample',
    'sandbox': '/sandboxes?key=sample',
    'mcp': '/mcp_servers?section=configuration&key=sample',
    'overlay': '/overlays?section=configuration&key=sample',
    'secret': '/secrets?section=secrets&key=sample',
    'secret_provider': '/secrets?section=secret_providers&key=sample',
    'pool': '/pools?section=configuration&key=sample',
    'plugin': '/system_settings?section=plugins&key=sample',
    'tls': '/system_settings?section=tls&key=sample',
    'cables': '/system_settings?section=cables&key=sample',
    'station': '/stations?section=configuration&key=sample',
    'unex': '/system_settings?section=unex&key=sample',
    'registry': '/system_settings?section=registry&key=sample',
  };
  for (final entry in destinations.entries) {
    test('the ${entry.key} bookmark redirects to its one rail page', () async {
      final link = '/roster?kind=${entry.key}&key=sample';
      final parser = OoRouteParser(onUnknown: (reason) => fail(reason));
      final target = await parser.parseRouteInformation(
        RouteInformation(uri: Uri.parse(link)),
      );
      expect(target.location, entry.value);
      expect(
        OoRailGroup.values
            .expand((group) => group.pages)
            .where((page) => page == target.page),
        hasLength(1),
      );
      final home = OoRecordHome.legacy[entry.key]!;
      expect(target.page, home.page);
      expect(redirectRosterRoute(home.route()), home.route());
    });
  }
  test('all record families are reachable and legacy scopes survive', () {
    expect(OoRecordHome.legacy.keys.toSet(), destinations.keys.toSet());
    expect(OoRecordHome.legacy.values.toSet(), OoRecordHome.values.toSet());
    expect(
      OoRecordHome.values.map((home) => home.kind).toSet(),
      hasLength(destinations.length),
    );
    expect(
      redirectRosterRoute(
        OoRoute.parseUri('app:/roster?kind=mcp&station_id=worker'),
      ).location,
      '/mcp_servers?section=configuration&station_id=worker',
    );
    expect(
      redirectRosterRoute(OoRoute.parseUri('app:/roster')).location,
      '/system_settings',
    );
    expect(
      redirectRosterRoute(OoRoute.parseUri('app:/roster?key=sample')).location,
      destinations['agent'],
    );
  });

  test('each domain has one rail group with its own destinations', () {
    expect(
      {
        for (final group in OoRailGroup.values)
          group.label: group.pages.map((page) => page.label).toList(),
      },
      {
        'Work': [
          'Overview',
          'Missions',
          'Runs',
          'Charges',
          'Green Ink',
          'Briefings',
          'Reports',
          'Sleepers',
        ],
        'Operations and people': ['Operations', 'Agents'],
        'Quartermaster': [
          'Loadouts',
          'Overlays',
          'MCP Servers',
          'Account Pools',
          'Sandboxes',
          'Secrets',
        ],
        'Machines': ['Stations', 'Theaters'],
        'Administration': [
          'Access',
          'Compartments',
          'System settings',
          'Timeline',
          'Audit',
        ],
      },
    );
  });

  testWidgets('a legacy cover bookmark opens its System settings section', (
    tester,
  ) async {
    await demoOpenAt(tester, const Size(1400, 1550), '/roster?kind=cover');
    expect(find.byKey(const ValueKey('rail-system_settings')), findsOneWidget);
    expect(find.text('Cover policies'), findsWidgets);
  });

  testWidgets('the phone drawer opens the same Sandboxes page', (tester) async {
    await demoOpenAt(tester, const Size(390, 844), '/');
    await tester.tap(find.text('More'));
    await tester.pumpAndSettle();
    final drawer = find.byType(NavigationDrawer);
    final sandboxes = find.descendant(
      of: drawer,
      matching: find.text('Sandboxes'),
    );
    await tester.scrollUntilVisible(
      sandboxes,
      280,
      scrollable: find.descendant(
        of: drawer,
        matching: find.byType(Scrollable),
      ),
    );
    await tester.tap(sandboxes);
    await tester.pumpAndSettle();
    expect(find.text('Sandboxes'), findsWidgets);
    expect(tester.takeException(), isNull);
  });
}
