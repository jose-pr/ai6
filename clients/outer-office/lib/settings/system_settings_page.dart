import 'package:material_ui/material_ui.dart';

import '../main.dart' show MissionBoard;
import '../roster/roster_page.dart';
import '../routes/oo_filters.dart';
import '../routes/oo_record_home.dart';
import '../routes/oo_route.dart';

/// Binds one record family to the existing editor and keeps its scope in the URL.
class RecordHomeView extends StatelessWidget {
  const RecordHomeView({
    required this.board,
    required this.home,
    required this.route,
    required this.onRoute,
    super.key,
  });

  final MissionBoard board;
  final OoRecordHome home;
  final OoRoute route;
  final ValueChanged<OoRoute> onRoute;

  @override
  Widget build(BuildContext context) => ConfigurationRecords(
    key: ValueKey(home),
    board: board,
    kind: home.kind,
    label: home.label,
    recordKey: route['key'],
    station: stationScopedKinds.contains(home.kind)
        ? route['station_id']
        : null,
    onClearKey: () => onRoute(route.without('key')),
    onStation: stationScopedKinds.contains(home.kind)
        ? (station) => onRoute(home.route(stationId: station))
        : null,
  );
}

/// Sections of one page for the configuration families it owns.
class RecordSections extends StatelessWidget {
  const RecordSections({
    required this.board,
    required this.homes,
    required this.route,
    required this.onRoute,
    super.key,
  });

  final MissionBoard board;
  final Iterable<OoRecordHome> homes;
  final OoRoute route;
  final ValueChanged<OoRoute> onRoute;

  @override
  Widget build(BuildContext context) {
    final readable = homes.where((home) => board.canReadRecords(home.kind));
    final requested = route['section'];
    if (requested != null &&
        !readable.any((home) => home.section == requested)) {
      return const Center(
        child: Text('This account may not read this section.'),
      );
    }
    return OoTabs(
      selected: requested,
      empty: 'No settings are available to this account.',
      onSelect: (section) => onRoute(
        readable.firstWhere((home) => home.section == section).route(),
      ),
      tabs: [
        for (final home in readable)
          (
            home.section!,
            home.label,
            RecordHomeView(
              board: board,
              home: home,
              route: requested == home.section ? route : home.route(),
              onRoute: onRoute,
            ),
          ),
      ],
    );
  }
}
