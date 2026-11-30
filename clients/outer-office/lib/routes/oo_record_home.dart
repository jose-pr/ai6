import '../shell/oo_shell.dart';
import 'oo_route.dart';

/// The configuration families and the pages that own them.
enum OoRecordHome {
  operation(
    'operations',
    'Operation configuration',
    OoPage.operations,
    'configuration',
  ),
  agent('agents', 'Agent configuration', OoPage.agents, 'configuration'),
  role('roles', 'Agent roles', OoPage.agents, 'role_configuration'),
  theater(
    'theaters',
    'Theater configuration',
    OoPage.theaters,
    'configuration',
  ),
  loadout(
    'loadouts',
    'Loadout configuration',
    OoPage.loadouts,
    'configuration',
  ),
  overlay(
    'overlays',
    'Overlay configuration',
    OoPage.overlays,
    'configuration',
  ),
  mcp('mcps', 'MCP server configuration', OoPage.mcpServers, 'configuration'),
  pool('pools', 'Account pool configuration', OoPage.pools, 'configuration'),
  sandbox('sandboxes', 'Sandbox profiles', OoPage.sandboxes),
  secret('secrets', 'Secrets', OoPage.secrets, 'secrets'),
  secretProvider(
    'secret_providers',
    'Secret providers',
    OoPage.secrets,
    'secret_providers',
  ),
  station('station', 'Station settings', OoPage.stations, 'configuration'),
  unex('unex', 'Universal Exports settings', OoPage.systemSettings, 'unex'),
  registry('registry', 'Registry limits', OoPage.systemSettings, 'registry'),
  tls('tls', 'TLS policy', OoPage.systemSettings, 'tls'),
  cables('cables', 'Cable relay', OoPage.systemSettings, 'cables'),
  plugin('plugins', 'Provider libraries', OoPage.systemSettings, 'plugins'),
  assistant(
    'assistant',
    "Moneypenny's settings",
    OoPage.systemSettings,
    'assistant',
  ),
  review('reviews', 'Review policies', OoPage.systemSettings, 'reviews'),
  cover('covers', 'Cover policies', OoPage.systemSettings, 'covers'),
  charge('charges', 'Charge defaults', OoPage.systemSettings, 'charges'),
  roster('roster', 'Roster settings', OoPage.systemSettings, 'roster');

  const OoRecordHome(this.kind, this.label, this.page, [this.section]);

  final String kind;
  final String label;
  final OoPage page;
  final String? section;

  OoRoute route({String? key, String? stationId}) =>
      OoRoute(page)
          .withField('section', section)
          .withField('key', key)
          .withField('station_id', stationId);

  /// The route words old bookmarks used, including the roster-wide settings.
  static const legacy = <String, OoRecordHome>{
    'operation': operation,
    'agent': agent,
    'role': role,
    'cover': cover,
    'review': review,
    'assistant': assistant,
    'roster': roster,
    'charge': charge,
    'theater': theater,
    'loadout': loadout,
    'sandbox': sandbox,
    'mcp': mcp,
    'overlay': overlay,
    'secret': secret,
    'secret_provider': secretProvider,
    'pool': pool,
    'plugin': plugin,
    'tls': tls,
    'cables': cables,
    'station': station,
    'unex': unex,
    'registry': registry,
  };
}
