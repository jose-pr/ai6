import 'package:flutter/foundation.dart' show SynchronousFuture;
import 'package:material_ui/material_ui.dart';

import '../shell/oo_shell.dart' show OoPage;
import '../roster/roster_page.dart' show stationScopedKinds;
import 'oo_record_home.dart';
import 'oo_route.dart';

/// What the app says when a web URL is not a route.
const unknownLinkNotice = 'Outer Office does not know this link';

/// Retains bookmarks and old Moneypenny cards while making the destination
/// canonical for URL copying, navigation and permission checks.
OoRoute redirectRosterRoute(OoRoute route) {
  if (route.page != OoPage.roster) return route;
  final key = route['key'];
  final station = route['station_id'];
  final kind = route['kind'] ?? (key == null ? null : 'agent');
  if (kind == null) return const OoRoute(OoPage.systemSettings);
  final home = OoRecordHome.legacy[kind]!;
  return switch (home) {
    OoRecordHome.operation when key != null => const OoRoute(
      OoPage.operations,
    ).withField('operation_id', key).withField('tab', 'configuration'),
    OoRecordHome.agent when key != null => const OoRoute(
      OoPage.agents,
    ).withField('tab', 'configuration').withField('agent', key),
    _ => home.route(
      key: key,
      stationId: stationScopedKinds.contains(home.kind) ? station : null,
    ),
  };
}

/// Reads a web location (the URL after `#`) as an [OoRoute], and writes one back. A location
/// that is not a route opens Overview and tells [onUnknown] why.
class OoRouteParser extends RouteInformationParser<OoRoute> {
  OoRouteParser({required this.onUnknown});

  final void Function(String reason) onUnknown;

  @override
  Future<OoRoute> parseRouteInformation(RouteInformation routeInformation) {
    try {
      return SynchronousFuture(
        redirectRosterRoute(OoRoute.fromLocation(routeInformation.uri)),
      );
    } on FormatException catch (error) {
      onUnknown(error.message);
      return SynchronousFuture(const OoRoute(OoPage.overview));
    }
  }

  @override
  RouteInformation restoreRouteInformation(OoRoute configuration) =>
      RouteInformation(uri: Uri.parse(configuration.location));
}

/// Holds the current [OoRoute] and builds the app for it: [shell] for every page, and [pages]
/// above the page the person came from while the route is `pages`.
///
/// A page change is a new history entry; a change of filters on the same page replaces the
/// current one, so browser back leaves the page instead of undoing each filter.
class OoRouterDelegate extends RouterDelegate<OoRoute>
    with ChangeNotifier, PopNavigatorRouterDelegateMixin<OoRoute> {
  OoRouterDelegate({required this.shell, this.pages});

  /// The app for a route that is not `pages`.
  final Widget Function(BuildContext context, OoRouterDelegate router) shell;

  /// Her pages, at the page a link names when it names one; `null` (or no builder), as before
  /// sign-in, shows only the page behind it.
  final Widget? Function(BuildContext context, String? pageId)? pages;

  static bool _above(OoRoute route) => route.page == OoPage.pages;

  @override
  final navigatorKey = GlobalKey<NavigatorState>();

  OoRoute _route = const OoRoute(OoPage.overview);
  OoRoute _behind = const OoRoute(OoPage.overview);
  String? _notice;

  /// The current route.
  OoRoute get route => _route;

  /// The page shown under her pages, or the current route.
  OoRoute get page => _above(_route) ? _behind : _route;

  /// [unknownLinkNotice] alone, never the link's own words, while it has not been dismissed.
  String? get notice => _notice;

  @override
  OoRoute get currentConfiguration => _route;

  @override
  Future<void> setNewRoutePath(OoRoute configuration) {
    _set(configuration);
    return SynchronousFuture(null);
  }

  /// Notes that a link opened Overview because it is not a route.
  void unknown(String reason) {
    _notice = unknownLinkNotice;
    notifyListeners();
  }

  void dismissNotice() {
    if (_notice == null) return;
    _notice = null;
    notifyListeners();
  }

  /// Whether Moneypenny's link or card opened the current route; any other change clears it.
  bool get openedByMoneypenny => _openedByMoneypenny;
  bool _openedByMoneypenny = false;

  /// Opens [route], from a [context] under the app's [Router].
  void go(BuildContext context, OoRoute route) {
    route = redirectRosterRoute(route);
    if (route == _route) return;
    final report = route.page == _route.page && !_hubStep(route)
        ? Router.neglect
        : Router.navigate;
    report(context, () {
      _notice = null;
      _set(route);
    });
  }

  /// Whether [route] picks another entity or tab of the hub the current route is on.
  bool _hubStep(OoRoute route) {
    final entity = hubEntityFields[route.page];
    return route['section'] != _route['section'] ||
        entity != null &&
            (route[entity] != _route[entity] || route['tab'] != _route['tab']);
  }

  /// Opens [route] from one of Moneypenny's links or cards: always a new history entry, so
  /// Back returns to the page before, and marked [openedByMoneypenny].
  void follow(BuildContext context, OoRoute route) {
    route = redirectRosterRoute(route);
    if (route == _route) {
      if (_openedByMoneypenny) return;
      _openedByMoneypenny = true;
      notifyListeners();
      return;
    }
    Router.navigate(context, () {
      _notice = null;
      _set(route, byMoneypenny: true);
    });
  }

  void _set(OoRoute route, {bool byMoneypenny = false}) {
    route = redirectRosterRoute(route);
    if (!_above(route)) _behind = route;
    if (route == _route && byMoneypenny == _openedByMoneypenny) return;
    _route = route;
    _openedByMoneypenny = byMoneypenny;
    notifyListeners();
  }

  @override
  Widget build(BuildContext context) {
    final pagesPage = _route.page == OoPage.pages
        ? pages?.call(context, _route['page_id'])
        : null;
    return Navigator(
      key: navigatorKey,
      pages: [
        MaterialPage<void>(
          key: const ValueKey('shell'),
          child: shell(context, this),
        ),
        if (pagesPage != null)
          MaterialPage<void>(key: const ValueKey('pages'), child: pagesPage),
      ],
      onDidRemovePage: (page) {
        if (page.key == const ValueKey('pages')) {
          _set(_behind);
        }
      },
    );
  }
}
