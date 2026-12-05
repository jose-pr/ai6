// ignore_for_file: invalid_use_of_internal_member
// ignore_for_file: implementation_imports

import 'shell/operation_names.dart';

import 'dart:async';
import 'dart:convert';
import 'dart:ui' show AppExitType;

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/src/widgets/_window.dart';
import 'package:material_ui/material_ui.dart';
import 'package:http/http.dart' as http;
import 'package:shared_preferences/shared_preferences.dart';
import 'package:guatiao/guatiao.dart' as guatiao;

import 'access/access_page.dart';
import 'compartments/compartments_page.dart';
import 'audit/audit_page.dart';
import 'agents/agent_hub.dart';
import 'access/person_hub.dart';
import 'shell/operator_popover.dart';
import 'agents/agents_page.dart';
import 'agents/scorecard.dart';
import 'pools/models_section.dart';
import 'assistant/assistant_controller.dart';
import 'assistant/chat_commands.dart';
import 'assistant/chat_layout.dart';
import 'assistant/chat_talk.dart';
import 'assistant/chat_popout.dart';
import 'assistant/chat_popout_app.dart';
import 'assistant/chat_region.dart';
import 'assistant/chat_window.dart';
import 'assistant/demo_conversation.dart';
import 'assistant/images.dart' show platformImageInput;
import 'assistant/mission_draft.dart';
import 'assistant/navigation_card.dart';
import 'assistant/own_agent_chat.dart' show OwnAgentLinks;
import 'assistant/agent_connector.dart' show AgentSources, forgetAgentsOf;
import 'assistant/mcp_tokens.dart';
import 'assistant/provider_chat.dart' show ProviderChats;
import 'assistant/own_agent_page.dart';
import 'assistant/pages.dart';
import 'assistant/transcripts.dart';
import 'controls/mission_actions.dart';
import 'green_ink/green_ink_page.dart';
import 'held/held_briefs_page.dart';
import 'issues/linked_issues.dart';
import 'pools/pools_page.dart';
import 'quartermaster/board_quartermaster.dart';
import 'quartermaster/loadouts_page.dart';
import 'quartermaster/mcp_servers_page.dart';
import 'quartermaster/overlays_page.dart';
import 'quartermaster/quartermaster_api.dart';
import 'sleepers/sleeper_summary.dart';
import 'sleepers/sleepers_page.dart';
import 'wire/board.g.dart';
import 'wire/mission.g.dart';
import 'wire/station.g.dart';
import 'reviews/mission_reviews.dart';
import 'charges/attachment.dart';
import 'charges/board_talk.dart';
import 'charges/charges_model.dart';
import 'charges/charges_page.dart';
import 'reports/reports_model.dart';
import 'reports/reports_page.dart';
import 'roster/found_libraries.dart';
import 'roster/record_editor.dart';
import 'forms/form_host.dart';
import 'roster/reported_providers.dart';
import 'roster/roster_page.dart';
import 'routes/browser_link.dart';
import 'routes/oo_filters.dart';
import 'routes/oo_route.dart';
import 'routes/oo_record_home.dart';
import 'settings/system_settings_page.dart';
import 'routes/oo_router.dart';
import 'stations/station_hub.dart';
import 'settings/oo_config.dart';
import 'settings/oo_config_file.dart';
import 'shell/app_window.dart';
import 'shell/demo_documents.dart';
import 'shell/oo_markdown.dart' show OoDocument;
import 'shell/attention_summary.dart';
import 'shell/board_reads.dart';
import 'shell/board_search.dart';
import 'shell/stay_signed_in.dart';
import 'shell/oo_shell.dart';
import 'operations/operation_tree.dart';
import 'shell/operations_page.dart';
import 'shell/missions_board.dart';
import 'shell/missions_page.dart';
import 'shell/new_mission_page.dart';
import 'shell/oo_empty.dart';
import 'shell/oo_freshness.dart';
import 'shell/oo_link.dart';
import 'shell/oo_search.dart';
import 'shell/overview_page.dart';
import 'shell/runs_page.dart';
import 'shell/sign_in_page.dart';
import 'shell/top_bar.dart' hide OoSearch;
import 'settings/settings_status.dart';
import 'theme/oo_art.dart';
import 'theme/oo_icon.dart';
import 'theme/oo_theme.dart';
import 'timeline/timeline_page.dart';
import 'widgets/oo_principals.dart';

const _apiOverride = String.fromEnvironment('OO_API');
const _demoMode = bool.fromEnvironment('OO_DEMO');

/// Universal Exports' origin: the `OO_API` define, else on the web the page's own origin, else
/// `ai6.cfg`'s `[unex] url`, else the loopback default.
Uri _apiOrigin(OoConfig config) => _apiOverride.isNotEmpty
    ? Uri.parse(_apiOverride)
    : kIsWeb
    ? Uri.base
    : config.unexUrl ?? Uri.parse('http://127.0.0.1:7082');

void main() {
  WidgetsFlutterBinding.ensureInitialized();
  LicenseRegistry.addLicense(() => fontLicenses(web: kIsWeb));
  if (kIsWeb) {
    unawaited(_startWeb());
    return;
  }
  _startDesktop();
}

/// The licences of the fonts the app ships, for its licence page: Roboto and Cinzel
/// everywhere, and on the [web] the Noto fallback fonts its build serves.
Stream<LicenseEntry> fontLicenses({required bool web}) async* {
  yield LicenseEntryWithLineBreaks(const [
    'Roboto',
  ], await rootBundle.loadString('assets/fonts/LICENSE-Roboto.txt'));
  yield LicenseEntryWithLineBreaks(const [
    'Cinzel',
  ], await rootBundle.loadString('assets/fonts/LICENSE-Cinzel.txt'));
  if (web) {
    yield LicenseEntryWithLineBreaks(const [
      'Noto fonts',
    ], await rootBundle.loadString('assets/fonts/LICENSE-Noto.txt'));
  }
}

Future<void> _startWeb() async {
  // The wasm is needed by the first terminal or form, which only a signed-in person reaches, so
  // the page does not wait for it; the board holds the first sign-in until it is ready.
  final runtime = _demoMode ? Future<String?>.value() : _loadTerminalRuntime();
  final appearance = AppearancePreferences.browser();
  final config = await loadWebConfig(Uri.base);
  OoRouteLimits.current = config.routeLimits;
  OoArtLimits.current = config.art;
  final board = MissionBoard(
    apiOrigin: _apiOrigin(config),
    demo: _demoMode,
    themeId: config.defaultTheme(warn: debugPrint),
    onThemeChanged: _demoMode ? appearance.saveTheme : null,
    onBackdropChanged: _demoMode ? appearance.saveBackdrop : null,
    webConfig: _demoMode ? null : config,
    webAppearance: _demoMode ? null : appearance,
    pollInterval: config.limits.refresh.runs,
    limits: config.limits,
  );
  board.followRuntime(runtime);
  // Only here: the session cookie is a browser's, and the desktop app's sign-in stays in memory.
  unawaited(board.resumeSignIn());
  if (_demoMode) {
    try {
      await appearance.restore(board);
    } on Object {
      // Browser storage unavailable: the defaults stand.
    }
  }

  final popups = browserPopups();
  if (popups != null && startedAsPopout(Uri.base)) {
    board.idlePrompts = false;
    runApp(
      ChatPopoutApp(board: board, chatSettings: config.chat, popups: popups),
    );
    return;
  }
  runApp(
    OuterOfficeApp(
      board: board,
      desktopWindows: false,
      chatSettings: config.chat,
    ),
  );
}

/// Loads the guatiao module; the error to show where it is needed when it cannot be.
Future<String?> _loadTerminalRuntime() async {
  try {
    await guatiao.loadModule(Uri.base.resolve('ai6_guatiao.wasm'));
    return null;
  } on Object {
    return 'The terminal protocol could not be initialized.';
  }
}

void _startDesktop() {
  final config = loadDesktopConfig();
  trustDesktopCa(config);
  OoRouteLimits.current = config.routeLimits;
  OoArtLimits.current = config.art;
  final appearance = AppearancePreferences(SharedPreferences.getInstance());
  final board = MissionBoard(
    apiOrigin: _apiOrigin(config),
    demo: _demoMode,
    themeId: config.defaultTheme(warn: debugPrint),
    onThemeChanged: appearance.saveTheme,
    onBackdropChanged: appearance.saveBackdrop,
    pollInterval: config.limits.refresh.runs,
    limits: config.limits,
  );
  runWidget(_DesktopWindowHost(board: board, chatSettings: config.chat));
  unawaited(appearance.restore(board).catchError((Object _) {}));
}

/// The person's appearance choices on this device: `oo.theme` holds a theme id or
/// `system`, `oo.backdrop` whether the wallpaper is painted.
/// Now in Unix seconds, from which the sample data's times are measured.
double _demoNow() => ooClock().millisecondsSinceEpoch / 1000;

class AppearancePreferences {
  AppearancePreferences(Future<SharedPreferences> preferences)
    : this._scoped(() => preferences, null);
  AppearancePreferences.browser()
    : this._scoped(SharedPreferences.getInstance, null);
  AppearancePreferences._scoped(this._load, this._scope);

  final Future<SharedPreferences> Function() _load;
  final String? _scope;

  static const themeKey = 'oo.theme';
  static const backdropKey = 'oo.backdrop';

  AppearancePreferences forPerson(Uri origin, String person) =>
      AppearancePreferences._scoped(_load, '${origin.origin}|$person');

  String _key(String key) => _scope == null ? key : '$key.$_scope';

  Future<void> saveTheme(String themeId) async {
    await (await _load()).setString(_key(themeKey), themeId);
  }

  Future<void> saveBackdrop(bool backdrop) async {
    await (await _load()).setBool(_key(backdropKey), backdrop);
  }

  Future<void> forgetTheme() async {
    await (await _load()).remove(_key(themeKey));
  }

  /// Applies the stored choices to [board]: a stored theme wins over the one it started
  /// with (`ai6.cfg`'s default), and an unknown one is Night Ops.
  Future<void> restore(MissionBoard board, {String? token}) async {
    final preferences = await _load();
    if (token != null && board.accessToken != token) return;
    final theme = preferences.getString(_key(themeKey));
    if (theme != null) board.restoreThemeId(theme);
    board.restoreBackdrop(preferences.getBool(_key(backdropKey)));
  }
}

class MissionBoard extends ChangeNotifier
    implements
        PageActions,
        TranscriptReads,
        ChatCommands,
        MissionDraftReads,
        OwnAgentApi,
        McpTokenApi {
  MissionBoard({
    required this.apiOrigin,
    this.demo = false,
    this.terminalRuntimeError,
    String themeId = 'night-ops',
    this.backdrop = true,
    this.onThemeChanged,
    this.onBackdropChanged,
    this.webConfig,
    this.webAppearance,
    this.assistantChannel,
    this.attachChannel,
    http.Client? client,
    Duration? pollInterval = RefreshSettings.defaultRuns,
    OoLimits limits = const OoLimits(),
  }) : themeId = ooThemePreference(themeId),
       _defaultPollInterval = pollInterval,
       _defaultLimits = limits,
       _client = client ?? http.Client() {
    if (demo) {
      runs = [
        RunSummary(
          operationId: 'G',
          missionId: 'mission-007',
          runId: 'preview-run-007',
          state: 'working',
          sequence: 18,
          updatedAt: _demoNow() - 90,
          stationId: 'station-control-01',
          agent: 'technical-officer',
        ),
        RunSummary(
          operationId: 'G',
          missionId: 'mission-007',
          runId: 'preview-run-008',
          state: 'blocked',
          sequence: 7,
          updatedAt: _demoNow() - 150,
          exposure: const ['tool:WebFetch'],
          stationId: 'station-control-01',
          agent: 'technical-officer',
        ),
        RunSummary(
          operationId: 'L',
          missionId: 'mission-021',
          runId: 'preview-run-021',
          state: 'done',
          sequence: 32,
          updatedAt: _demoNow() - 7200,
          stationId: 'station-remote-02',
        ),
      ];
      missionBriefs = const [
        MissionBriefSummary(
          operationId: 'G',
          missionId: 'mission-007',
          name: 'Review the requested change',
          prompt: 'Review the requested change and report findings.',
          agentId: 'technical-officer',
          roleId: 'case-officer',
          handlerProvider: 'claude',
          terminalProvider: 'pty',
          workingDirectory: 'C:/operations/field',
          model: 'claude-sonnet',
          effort: 'high',
          environmentKeys: ['AI6_MISSION_ID'],
          stationId: 'station-control-01',
          theaterId: 'local',
          origin: BriefOrigin(
            origin: 'operator',
            principal: 'demo-operator',
            receivedBy: 'universal-exports',
          ),
        ),
      ];
      missionRuns = const {
        ('G', 'mission-007'): [
          MissionRunSummary(
            number: 1,
            station: 'station-remote-02',
            theater: 'local',
            status: 'lost',
            lost:
                'Station "station-remote-02" went dark with Theater "local"; '
                'its harness ran on that Station\'s own host',
            checkpointBranch: 'mission-007-review',
          ),
          MissionRunSummary(
            number: 2,
            station: 'station-control-01',
            theater: 'local',
            status: 'active',
          ),
        ],
      };
      auditEntries = [
        AuditEntrySummary(
          id: 'preview-audit-001',
          actor: 'operator-007',
          action: 'mission.create.requested',
          operation: 'G',
          target: 'oo--mission-007',
          at: _demoNow() - 600,
        ),
      ];
      userSession = const UserSessionSummary(
        personId: 'preview-operator',
        name: 'preview-operator',
        displayName: 'Preview Operator',
        groups: ['preview'],
        expiresAt: 0,
        operations: [
          UserOperationAccess(
            operationId: 'G',
            actions: [
              'mission.read',
              'mission.control',
              'run.read',
              'audit.read',
              'agent.read',
            ],
          ),
        ],
        stations: [
          UserStationAccess(
            stationId: 'station-control-01',
            actions: ['station.read', 'station.configure', 'station.enroll'],
          ),
        ],
        globalActions: ['assistant.own_agent'],
        moneypenny: true,
      );
      _demoAgentLinks = [
        AgentLink(
          linkId: 'demo-link-1',
          personId: 'preview-operator',
          label: 'work-laptop',
          peerId: 'sha256:a1b2c3d4e5f60718293a4b5c6d7e8f90112233445566778899aabbccddeeff00',
          createdAt: _demoNow() - 7200,
          pending: false,
          confirmedAt: _demoNow() - 7100,
          lastSeen: _demoNow() - 1800,
          connected: true,
          tools: true,
        ),
        AgentLink(
          linkId: 'demo-link-2',
          personId: 'preview-operator',
          label: 'home-desktop',
          peerId: 'sha256:11223344556677889900aabbccddeeff00112233445566778899aabbccddeeff',
          createdAt: _demoNow() - 90,
          pending: true,
          connected: true,
          tools: false,
        ),
        AgentLink(
          linkId: 'demo-link-3',
          personId: 'preview-operator',
          label: 'ci-runner-box',
          peerId: 'sha256:deadbeefcafebabe00112233445566778899aabbccddeeff0011223344556677',
          createdAt: _demoNow() - 86400,
          pending: false,
          confirmedAt: _demoNow() - 86300,
          lastSeen: _demoNow() - 3600,
          connected: false,
          tools: false,
        ),
      ];
      stationBoard = StationBoardSummary(
        headquartersStation: 'station-control-01',
        stations: [
          StationSummary(
            stationId: 'station-control-01',
            healthy: true,
            headquarters: true,
            seen: _demoNow() - 2,
            roles: ['control', 'execution'],
            running: 2,
            capacity: 4,
            operations: ['G'],
            headOfStation: StationLogReport(
              at: _demoNow().round() - 600,
              agent: '007',
              summary:
                  '# Chief of Station report\n\nTheaters are ready. Tracked as OPS-12 and '
                  'acme/demo#12, continuing mission-007.',
            ),
            resources: HostResources(
              sampledAt: _demoNow().round() - 8,
              cpus: 8,
              cpuPercent: 20,
              load1m: 1.2,
              memoryTotalMb: 16384,
              memoryAvailableMb: 10240,
            ),
            theaters: [
              TheaterSummary(id: 'local', access: 'local'),
              TheaterSummary(
                id: 'build-box',
                access: 'ssh',
                host: 'build.example.net',
                labels: {'os': 'linux'},
              ),
            ],
          ),
          StationSummary(
            stationId: 'station-remote-02',
            healthy: false,
            headquarters: false,
            seen: _demoNow() - 2,
            roles: ['execution'],
            running: 0,
            capacity: 4,
            operations: ['L'],
          ),
        ],
      );
      heldBriefs = _demoHeldBriefs('G');
      missionProposals = _demoMissionProposals;
      greenInkRequests = _demoGreenInk('G');
      attention = _demoAttention();
      for (final source in BoardSource.values) {
        _freshness[source] = OoFreshness.live;
        _lastGood[source] = ooClock();
      }
      loading = false;
      return;
    }
    unawaited(refresh());
    _startPolling();
  }

  void _startPolling() {
    _poll?.cancel();
    final page = _cadence?.page ?? OoPage.overview;
    final every = pollInterval;
    _cadence = every == null
        ? null
        : (BoardCadence(every: every, settings: limits.refresh)
            ..page = page
            ..visible = visible);
    _poll = every == null ? null : Timer.periodic(every, (_) => _tick());
  }

  @override
  final Uri apiOrigin;
  final bool demo;

  /// How often the board reads again; `null` reads only when asked.
  Duration? get pollInterval =>
      _personalConfig == null ? _defaultPollInterval : limits.refresh.runs;
  final Duration? _defaultPollInterval;

  /// `ai6.cfg`'s refresh, control, page, terminal and input settings.
  OoLimits get limits => _personalConfig?.limits ?? _defaultLimits;
  final OoLimits _defaultLimits;

  /// Public settings at web startup. The signed-in person's record takes over when available.
  final OoConfig? webConfig;
  final AppearancePreferences? webAppearance;
  OoConfig? _personalConfig;

  ChatSettings? get webChatSettings => (_personalConfig ?? webConfig)?.chat;
  String? terminalRuntimeError;

  /// Completes once the module the terminals and forms need has loaded or failed; a sign-in waits
  /// for it so that nothing drawn after it finds the module missing.
  Future<void> runtimeReady = Future<void>.value();

  /// Follows the module's load: its error, if any, becomes [terminalRuntimeError].
  void followRuntime(Future<String?> loading) {
    runtimeReady = loading.then((error) {
      if (error == null) return;
      terminalRuntimeError = error;
      notifyListeners();
    });
  }

  final Future<void> Function(String themeId)? onThemeChanged;
  final Future<void> Function(bool backdrop)? onBackdropChanged;

  /// Opens the channel to Moneypenny; without one, her socket on [apiOrigin]. Tests give a
  /// fake one.
  final AssistantChannel Function()? assistantChannel;

  /// Opens the attach socket to a Run; without one, the gateway's. Tests give a fake one.
  final AttachChannel Function()? attachChannel;
  final http.Client _client;
  late final browserLinks = BrowserLinks.forBoard(
    apiOrigin,
    _client,
    () => accessToken,
    () => limits.terminal.connectTimeout,
  );
  Timer? _poll;

  /// What the timer reads and when; null with no [pollInterval].
  BoardCadence? _cadence;

  /// Whether the timer's last read is still out: a slow link gets no second one on top.
  bool _reading = false;

  /// Whether the tab or window can be seen; hidden, the board and the pages' own timers back
  /// off (`[refresh] hidden`).
  @override
  bool visible = true;
  List<RunSummary> runs = const [];
  List<MissionBriefSummary> missionBriefs = const [];

  /// Every run at each Mission, by (Operation, Mission), first first.
  Map<(String, String), List<MissionRunSummary>> missionRuns = const {};

  /// What each Mission is called now, by (Operation, Mission UID).
  Map<(String, String), String> missionHandles = const {};

  /// Tokens each Mission's conversation holds, an estimate, for the Missions that report one.
  Map<(String, String), int> missionConversation = const {};

  /// Where each Mission with no Run stands, by (Operation, Mission UID): queued, waiting,
  /// retrying a start, or failed before one.
  Map<(String, String), PendingMission> missionPending = const {};

  /// The Missions the board lists: those with a Run, then those with none yet.
  List<MissionGroup> missionGroups() {
    final started = groupMissions(runs);
    final seen = {
      for (final group in started) (group.operationId, group.missionId),
    };
    final waiting = [
      for (final entry in missionPending.entries)
        if (!seen.contains(entry.key))
          MissionGroup(
            operationId: entry.key.$1,
            missionId: entry.key.$2,
            runs: const [],
            pending: entry.value,
          ),
    ];
    if (waiting.isEmpty) return started;
    return sortedMissionGroups([...started, ...waiting]);
  }

  List<AuditEntrySummary> auditEntries = const [];

  /// The briefs vetting holds, in the Operations whose held briefs this account may review.
  List<HeldBriefSummary> heldBriefs = const [];

  /// The Mission proposals waiting for a decision, in the Operations where this account may
  /// decide them; read at most every `ai6.cfg`'s `[oo.refresh] slow`, not with each refresh.
  List<MissionProposalSummary> missionProposals = const [];

  /// The green ink requests waiting for a decision, in the Operations where this account may
  /// decide them; read at most every `[refresh] slow`.
  List<GreenInkRequestSummary> greenInkRequests = const [];

  /// What needs the person, as the gateway derived it for this page and for Moneypenny alike;
  /// null until it has been read.
  AttentionSummary? attention;
  DateTime? _slowAt;

  final _freshness = <BoardSource, OoFreshness>{
    for (final source in BoardSource.values) source: OoFreshness.loading,
  };
  final _lastGood = <BoardSource, DateTime>{};
  final _unread = <BoardSource, Map<String, String>>{};

  /// The Operations whose last read of [source] failed while others answered, each with why.
  Map<String, String> unreadOperations(BoardSource source) =>
      _unread[source] ?? const {};

  /// How current what the board holds from [source] is.
  OoFreshness freshness(BoardSource source) => _freshness[source]!;

  /// When [source] was last read successfully; `null` before it was.
  DateTime? lastUpdated(BoardSource source) => _lastGood[source];

  /// Whether the gateway answered nothing usable to the last read of the board, so what is
  /// shown is the last it said.
  bool get unreachable => switch (freshness(BoardSource.board)) {
    OoFreshness.stale || OoFreshness.unavailable => true,
    _ => false,
  };

  /// The sources whose state does not let the board say "nothing" about what they cover:
  /// anything not read and current.
  List<BoardSource> gaps(Iterable<BoardSource> sources) => [
    for (final source in sources)
      if (freshness(source) != OoFreshness.live) source,
  ];

  void _live(BoardSource source) {
    _freshness[source] = OoFreshness.live;
    _lastGood[source] = ooClock();
  }

  /// A read of [source] failed: its last data stays, marked stale, or it is unavailable when
  /// there never was any; a 403 means the person may not see it.
  void _failed(BoardSource source, {bool forbidden = false}) {
    _freshness[source] = forbidden
        ? OoFreshness.noAccess
        : _lastGood.containsKey(source)
        ? OoFreshness.stale
        : OoFreshness.unavailable;
  }

  /// The controls the person asked for, one per Mission (the latest), in this sign-in only.
  Map<(String, String), PendingControl> requests = const {};

  /// Whether a request for the Mission has not reached its end.
  bool requestInProgress(String operationId, String missionId) =>
      requests[(operationId, missionId)]?.open ?? false;

  /// The requests that have not reached their end, oldest first.
  List<PendingControl> get openRequests => [
    for (final request in requests.values)
      if (request.open) request,
  ];

  void _request(PendingControl request) {
    requests = Map.unmodifiable({
      ...requests,
      (request.operationId, request.missionId): request,
    });
    notifyListeners();
  }

  UserSessionSummary? _userSession;
  UserSessionSummary? get userSession => _userSession;
  set userSession(UserSessionSummary? session) {
    if (!setEquals(_searchAccess(_userSession), _searchAccess(session))) {
      _searchEpoch++;
      _loadedAgents.clear();
      _loadedIssues.clear();
      _loadedCharges = const [];
      _loadedReports = const [];
      _agentLinksForbidden = false;
    }
    _userSession = session;
    OperationNames.use({
      for (final operation
          in session?.operations ?? const <UserOperationAccess>[])
        operation.operationId: ?operation.name,
    });
  }

  /// Loaded by the corresponding pages. A permission change invalidates cached
  /// results and any in-flight reads under the old permissions.
  int _searchEpoch = 0;
  final _loadedAgents = <String, List<AgentSummary>>{};
  final _loadedIssues = <(String, String), List<String>>{};
  List<ChargeSummary> _loadedCharges = const [];
  List<ReportSummary> _loadedReports = const [];

  static Set<(String, String, String)> _searchAccess(
    UserSessionSummary? session,
  ) => {
    if (session != null) ...{
      ('person', session.personId, ''),
      for (final group in session.groups) ('group', group, ''),
      for (final op in session.operations) ...{
        for (final action in op.actions) ('operation', op.operationId, action),
        for (final compartment in op.compartments)
          ('compartment', op.operationId, compartment),
      },
      for (final station in session.stations)
        for (final action in station.actions)
          ('station', station.stationId, action),
      for (final action in session.reports) ('reports', action, ''),
      for (final action in session.config['charges'] ?? const <String>[])
        ('charges', action, ''),
      for (final action in session.globalActions) ('global', action, ''),
    },
  };

  Iterable<(String, AgentSummary)> get loadedAgents sync* {
    for (final operation in agentOperations) {
      for (final agent
          in demo
              ? _demoAgents
              : _loadedAgents[operation] ?? const <AgentSummary>[]) {
        yield (operation, agent);
      }
    }
  }

  List<ChargeSummary> get loadedCharges => demo ? _demoCharges : _loadedCharges;
  List<ReportSummary> get loadedReports =>
      demo ? _demoReports.reports : _loadedReports;

  List<String> loadedIssueKeys(String operation, String mission) =>
      _loadedIssues[(operation, mission)] ?? const [];

  StationBoardSummary stationBoard = const StationBoardSummary(
    headquartersStation: null,
    stations: [],
  );
  String? error;
  String? loginError;

  /// When the login limit lets the next try through, after a `429` that said how long.
  DateTime? loginRetryAt;

  /// The sign-in that has passed its first step and waits for the next, as the gateway named it.
  String? pendingSignIn;

  /// What the waiting sign-in may be given next: `totp`, `recovery_code`.
  List<String> pendingMethods = const [];

  /// When the waiting sign-in runs out, by the gateway's own count of seconds.
  DateTime? pendingEnds;

  /// How long the login limit still holds the person off; `null` once it does not.
  Duration? get loginWait {
    final at = loginRetryAt;
    if (at == null) return null;
    final left = at.difference(ooClock());
    return left > Duration.zero ? left : null;
  }

  /// Forgets a refusal whose wait is over.
  void clearLoginWait() {
    loginRetryAt = null;
    notifyListeners();
  }

  String? accessToken;

  /// Whether the app is asking the gateway to resume a sign-in, so nothing asks for a password
  /// yet.
  bool resuming = false;

  /// When [accessToken] stops being accepted and when renewing it stops, Unix seconds, as the
  /// gateway last said; with no end, renewing never stops.
  double? _tokenExpiresAt;
  double? _tokenEndsAt;

  /// The token's next step: its renewal, or telling the person once nothing can move it. It
  /// does not rest on the board's poll, which `ai6.cfg` may turn off.
  Timer? _tokenTimer;

  /// When the sign-in ends, from the moment the person is told until they dismiss it.
  DateTime? signInEnding;

  /// Whether any input reached the app since the token was last renewed. A renewal due with
  /// none asks the person first ([idleEnds]); signing in counts as input.
  bool _active = false;

  /// Whether a renewal due with no input asks the person; a pop-out never does, since the page
  /// that opened it asks.
  bool idlePrompts = true;

  /// While the "Stay signed in?" question is up: when the sign-in ends if nobody answers.
  DateTime? idleEnds;

  /// Signs out at [idleEnds].
  Timer? _idleTimer;

  /// When the gateway's idle limit ends the token, or the token's end when it has none.
  DateTime? _idleDeadline;

  /// Counts renewals, so a pop-out is told it may report input again.
  final renewals = ValueNotifier<int>(0);

  /// Notes input: a key, a pointer or a scroll, in this page or in a pop-out of it.
  void markActive() => _active = true;

  /// The person answered "Stay signed in": renews at once and closes the question.
  Future<void> staySignedIn() async {
    _endIdleQuestion();
    notifyListeners();
    await _renewToken();
    _active = false;
  }

  void _endIdleQuestion() {
    _idleTimer?.cancel();
    _idleTimer = null;
    idleEnds = null;
  }

  /// The renewal is due: silently when there was input, else the question.
  void _renewDue() {
    final deadline = _idleDeadline;
    if (_active || !idlePrompts || deadline == null) {
      _active = false;
      unawaited(_renewToken());
      return;
    }
    idleEnds = deadline;
    _idleTimer = Timer(deadline.difference(ooClock()), _idledOut);
    notifyListeners();
  }

  /// Nobody answered: signs out, telling the gateway so far as it can be reached.
  void _idledOut() {
    final token = accessToken;
    _signedOut('You were signed out because you were idle. Sign in again.');
    if (token != null) {
      unawaited(
        _client
            .post(
              apiOrigin.resolve('/v1/auth/logout'),
              headers: {'authorization': 'Bearer $token'},
            )
            .then<void>((_) {}, onError: (Object _) {}),
      );
    }
  }

  /// The person has read it; it does not come back in this sign-in.
  void dismissSignInEnding() {
    signInEnding = null;
    notifyListeners();
  }

  bool loading = true;

  /// The person's theme: a theme id or `system` ([ooThemePreference]).
  String themeId;

  /// Whether the theme's wallpaper is painted where one may be.
  bool backdrop;

  /// Switches to a theme id or `system` and stores the choice.
  void setThemeId(String themeId) {
    restoreThemeId(themeId);
    final persist = _personAppearance?.saveTheme ?? onThemeChanged;
    if (persist != null) {
      unawaited(persist(this.themeId).catchError((Object _) {}));
    }
  }

  /// Applies a stored theme preference without storing it again; absent or unknown is
  /// Night Ops.
  void restoreThemeId(String? themeId) {
    final theme = ooThemePreference(themeId);
    if (theme == this.themeId) return;
    this.themeId = theme;
    notifyListeners();
  }

  /// Turns the wallpaper on or off and stores the choice.
  void setBackdrop(bool backdrop) {
    restoreBackdrop(backdrop);
    final persist = _personAppearance?.saveBackdrop ?? onBackdropChanged;
    if (persist != null) {
      unawaited(persist(backdrop).catchError((Object _) {}));
    }
  }

  /// Applies a stored wallpaper preference without storing it again; absent is on.
  void restoreBackdrop(bool? backdrop) {
    if ((backdrop ?? true) == this.backdrop) return;
    this.backdrop = backdrop ?? true;
    notifyListeners();
  }

  AppearancePreferences? get _personAppearance {
    final id = userSession?.personId;
    return id == null ? null : webAppearance?.forPerson(apiOrigin, id);
  }

  /// Loads the person's settings, or the public deployment settings before their first save.
  Future<Map<String, Object?>> loadOoPreferences() async {
    final deployment = webConfig!;
    final saved = await _readOoPreferences();
    return {
      ...(saved ?? deployment.settings),
      'assets': ?deployment.settings['assets'],
    };
  }

  static const _ooPreferencesPath = '/v1/user/oo-preferences';
  static const _ooPreferencesTimeout = Duration(seconds: 10);

  Future<Map<String, Object?>?> _readOoPreferences() async {
    final token = accessToken;
    if (token == null) throw StateError('Sign in to read your settings.');
    final response = await _client
        .get(
          apiOrigin.resolve(_ooPreferencesPath),
          headers: {'authorization': 'Bearer $token'},
        )
        .timeout(_ooPreferencesTimeout);
    if (accessToken != token) throw StateError('Sign-in changed.');
    if (response.statusCode != 200) {
      throw StateError(
        'The gateway could not load your settings (${response.statusCode}).',
      );
    }
    final value =
        (jsonDecode(response.body) as Map<String, Object?>)['settings'];
    return value as Map<String, Object?>?;
  }

  /// Saves the web settings through Universal Exports for the current sign-in.
  Future<void> saveOoPreferences(Map<String, Object?> settings) async {
    final token = accessToken;
    if (token == null) throw StateError('Sign in to save your settings.');
    final saved = OoConfig.fromDocument({'oo': settings});
    final response = await _client
        .put(
          apiOrigin.resolve(_ooPreferencesPath),
          headers: {
            'authorization': 'Bearer $token',
            'content-type': 'application/json',
          },
          body: jsonEncode(settings),
        )
        .timeout(_ooPreferencesTimeout);
    if (accessToken != token) throw StateError('Sign-in changed.');
    if (response.statusCode != 200) {
      final reason = response.statusCode == 400 && response.body.length < 512
          ? response.body
          : 'The gateway refused your settings (${response.statusCode}).';
      throw FormatException(reason);
    }
    if (saved.theme != (_personalConfig ?? webConfig)?.theme) {
      try {
        await _personAppearance?.forgetTheme();
      } on Object {
        // The gateway has saved the settings even if local storage is unavailable.
      }
    }
  }

  void _applyWebConfig(OoConfig? personal) {
    final deployment = webConfig;
    if (deployment == null) return;
    _personalConfig = personal;
    final effective = personal ?? deployment;
    themeId = effective.defaultTheme();
    backdrop = true;
    OoRouteLimits.current = effective.routeLimits;
    OoArtLimits.current = effective.art;
    _startPolling();
  }

  Future<UserSessionSummary> loadUserSession() async {
    final token = accessToken;
    if (token == null) {
      throw StateError('Sign in before viewing account details.');
    }
    final response = await _client.get(
      apiOrigin.resolve('/v1/user/profile'),
      headers: {'authorization': 'Bearer $token'},
    );
    if (response.statusCode != 200) {
      throw StateError('The gateway refused account details.');
    }
    final profile = UserSessionSummary.fromJson(
      jsonDecode(response.body) as Map<String, dynamic>,
    );
    userSession = profile;
    notifyListeners();
    return profile;
  }

  bool canReadMissions(String operationId) =>
      userSession?.operations.any(
        (operation) =>
            operation.operationId == operationId &&
            operation.actions.contains('mission.read'),
      ) ??
      false;

  /// Operations of the Station board whose Missions this account may read, so a
  /// placement preview can be asked for them.
  List<String> get previewOperations =>
      (stationBoard.stations.expand((station) => station.operations).toSet()
            ..removeWhere((operation) => !canReadMissions(operation)))
          .toList()
        ..sort();

  @override
  Future<DraftPlacement?> placement(String operationId) async {
    try {
      final preview = await loadPlacementPreview(operationId);
      final best = preview.choices.firstOrNull;
      return DraftPlacement(
        best: best == null
            ? null
            : '${best.station} · ${best.theater} · Agent ${best.agent}',
        reasons: [
          for (final rejection in preview.rejections)
            '${rejection.subject.isEmpty ? 'Any' : rejection.subject}: '
                '${rejection.reason}',
        ],
      );
    } on Object {
      // A preview this account may not read, or that failed, is left out of the card.
      return null;
    }
  }

  @override
  MissionStanding? standing(String operationId, String missionId) {
    for (final group in missionGroups()) {
      if (group.operationId == operationId && group.missionId == missionId) {
        return MissionStanding(group.state, reason: group.reason);
      }
    }
    return null;
  }

  @override
  Future<String?> finalReport(String operationId, String missionId) async =>
      (await loadLatestRun(operationId, missionId))?.finalReport;

  Future<PlacementPreview> loadPlacementPreview(String operationId) async {
    if (demo) {
      return const PlacementPreview(
        operationId: 'G',
        policyStation: 'station-control-01',
        choices: [
          PlacementChoice(
            station: 'station-control-01',
            theater: 'local',
            agent: '007',
            mode: 'field',
            score: 1.03,
          ),
        ],
        rejections: [
          PlacementRejection(
            station: 'station-remote-02',
            reason: 'it has not checked in for 120 seconds (gone dark)',
          ),
        ],
      );
    }
    final token = accessToken;
    if (token == null) {
      throw StateError('Sign in before previewing placement.');
    }
    final response = await _client.get(
      apiOrigin.resolve(
        '/v1/user/operations/${Uri.encodeComponent(operationId)}/placement-preview',
      ),
      headers: {'authorization': 'Bearer $token'},
    );
    if (response.statusCode == 403) throw const PlacementForbidden();
    if (response.statusCode != 200) {
      throw StateError('The gateway refused the placement preview.');
    }
    return PlacementPreview.fromJson(
      jsonDecode(response.body) as Map<String, dynamic>,
    );
  }

  /// Whether this account holds [action] on the Operation.
  bool hasOperationAction(String operationId, String action) =>
      userSession?.operations.any(
        (operation) =>
            operation.operationId == operationId &&
            operation.actions.contains(action),
      ) ??
      false;

  /// How long ago a Unix time was, in words.
  String describeAge(double at) {
    final seconds = (DateTime.now().millisecondsSinceEpoch / 1000 - at).round();
    if (seconds < 90) return 'just now';
    if (seconds < 5400) return '${(seconds / 60).round()} minutes ago';
    if (seconds < 129600) return '${(seconds / 3600).round()} hours ago';
    return '${(seconds / 86400).round()} days ago';
  }

  bool canCreateMission(String operationId) =>
      userSession?.operations.any(
        (operation) =>
            operation.operationId == operationId &&
            operation.actions.contains('mission.create'),
      ) ??
      false;

  bool canControlMission(String operationId) =>
      userSession?.operations.any(
        (operation) =>
            operation.operationId == operationId &&
            operation.actions.contains('mission.control'),
      ) ??
      false;

  /// Whether this person may delete settled Missions of [operationId] (`mission.delete`).
  bool canDeleteMission(String operationId) =>
      userSession?.operations.any(
        (operation) =>
            operation.operationId == operationId &&
            operation.actions.contains('mission.delete'),
      ) ??
      false;

  /// Whether this person may delete ended Runs of [operationId] (`run.delete`).
  bool canDeleteRun(String operationId) =>
      userSession?.operations.any(
        (operation) =>
            operation.operationId == operationId &&
            operation.actions.contains('run.delete'),
      ) ??
      false;

  /// The latest control asked for each Mission, by Operation and Mission ID.
  Map<(String, String), ControlStatusSummary> controls = const {};
  int _controlSerial = 0;

  /// Keeps [status] as the latest control of its Mission and moves the Mission's request to
  /// where it stands: accepted while open, applied or refused once the Station answered, and
  /// with [ended], outcome unknown when it is still open.
  void _recordControl(
    ControlStatusSummary status,
    String action, {
    bool ended = false,
  }) {
    controls = Map.unmodifiable({
      ...controls,
      (status.operationId, status.missionId): status,
    });
    final stage = switch (status.status) {
      'applied' => ControlStage.applied,
      'rejected' || 'expired' => ControlStage.refused,
      _ => ended ? ControlStage.unknown : ControlStage.accepted,
    };
    requests = Map.unmodifiable({
      ...requests,
      (status.operationId, status.missionId): PendingControl(
        operationId: status.operationId,
        missionId: status.missionId,
        action: action,
        stage: stage,
        controlId: status.controlId,
        stationId: status.stationId,
      ),
    });
    notifyListeners();
  }

  /// Asks the Station holding a Mission to cancel, retry, resume or interrupt it, and
  /// follows the control for up to [wait] until the Station reports its outcome. The request
  /// is open (sending, accepted, then outcome unknown if the wait ends first) until the
  /// Station applies or refuses it; [checkControl] reads it again without asking twice.
  Future<ControlStatusSummary> requestControl({
    required String operationId,
    required String missionId,
    required String action,
    String? agent,
    String? message,
    String? runId,
    Duration? wait,
    Duration? pollEvery,
  }) async {
    if (demo) {
      throw StateError('Mission controls are unavailable in preview.');
    }
    if (!canControlMission(operationId)) {
      throw StateError(
        'This account cannot control Missions in this Operation.',
      );
    }
    final token = accessToken;
    if (token == null) {
      throw StateError('Sign in before controlling a Mission.');
    }
    if (requestInProgress(operationId, missionId)) {
      throw StateError('A request is in progress for this Mission.');
    }
    final path =
        '/v1/user/operations/${Uri.encodeComponent(operationId)}'
        '/missions/${Uri.encodeComponent(missionId)}/actions';
    _request(
      PendingControl(
        operationId: operationId,
        missionId: missionId,
        action: action,
        stage: ControlStage.sending,
      ),
    );
    void dropRequest() {
      requests = Map.unmodifiable(
        {...requests}..remove((operationId, missionId)),
      );
      notifyListeners();
    }

    final http.Response response;
    try {
      response = await _client.post(
        apiOrigin.resolve(path),
        headers: {
          'authorization': 'Bearer $token',
          'content-type': 'application/json',
        },
        body: jsonEncode({
          'action': action,
          'idempotency_key':
              'oo-${DateTime.now().microsecondsSinceEpoch}-${_controlSerial++}',
          'agent': ?agent,
          'message': ?message,
          'run_id': ?runId,
        }),
      );
    } on Object {
      dropRequest();
      rethrow;
    }
    if (response.statusCode != 202 && response.statusCode != 200) {
      dropRequest();
      throw StateError(switch (response.statusCode) {
        403 => 'This account cannot control Missions in this Operation.',
        404 =>
          'Universal Exports does not know this Mission in this Operation.',
        409 => 'The Mission moved on to another Run; refresh and try again.',
        503 => 'No Station can take the control now; try again shortly.',
        _ => 'The gateway refused the control.',
      });
    }
    var status = ControlStatusSummary.fromJson(
      jsonDecode(response.body) as Map<String, dynamic>,
    );
    _recordControl(status, action);
    // The wait counts the pauses, not the clock, so a long wait is the same everywhere.
    var waited = Duration.zero;
    final limit = wait ?? limits.controls.wait;
    final pause = pollEvery ?? limits.controls.poll;
    while (status.isOpen && waited < limit) {
      await Future<void>.delayed(pause);
      waited += pause;
      if (accessToken != token) return status;
      final polled = await _client.get(
        apiOrigin.resolve('$path/${Uri.encodeComponent(status.controlId)}'),
        headers: {'authorization': 'Bearer $token'},
      );
      if (polled.statusCode != 200) break;
      status = ControlStatusSummary.fromJson(
        jsonDecode(polled.body) as Map<String, dynamic>,
      );
      _recordControl(status, action);
    }
    _recordControl(status, action, ended: true);
    await refresh();
    return status;
  }

  /// Reads the control a Mission's open request names once more, never asking again.
  Future<ControlStatusSummary?> checkControl(
    String operationId,
    String missionId,
  ) async {
    final request = requests[(operationId, missionId)];
    final controlId = request?.controlId;
    final token = accessToken;
    if (request == null || controlId == null || token == null || demo) {
      return null;
    }
    final polled = await _client.get(
      apiOrigin.resolve(
        '/v1/user/operations/${Uri.encodeComponent(operationId)}'
        '/missions/${Uri.encodeComponent(missionId)}/actions/'
        '${Uri.encodeComponent(controlId)}',
      ),
      headers: {'authorization': 'Bearer $token'},
    );
    if (polled.statusCode != 200 || accessToken != token) return null;
    final status = ControlStatusSummary.fromJson(
      jsonDecode(polled.body) as Map<String, dynamic>,
    );
    _recordControl(status, request.action, ended: true);
    return status;
  }

  List<String> get proposalOperations => demo
      ? const ['G']
      : userSession?.operations
                .where((operation) => canCreateMission(operation.operationId))
                .map((operation) => operation.operationId)
                .toList(growable: false) ??
            const [];

  /// The attention summary of the preview data, in the gateway's shape.
  static AttentionSummary _demoAttention() {
    final now = _demoNow();
    AttentionEntry entry(
      String id,
      String kind,
      String title,
      String scope,
      Map<String, Object> route, {
      AttentionCondition condition = AttentionCondition.current,
      String? detail,
      double? since,
    }) => AttentionEntry(
      id: id,
      kind: kind,
      condition: condition,
      title: title,
      detail: detail,
      scope: scope,
      checkedAt: now,
      since: since,
      route: OoRoute.fromJson(route),
    );
    return AttentionSummary(
      checkedAt: now,
      scopeLabel: 'All accessible Operations',
      headline: '',
      complete: true,
      coverage: const [],
      items: [
        entry(
          'station_dark:station-remote-02',
          'station_dark',
          'Station station-remote-02 has gone dark',
          'station:station-remote-02',
          {'page': 'stations', 'station_id': 'station-remote-02'},
          since: now - 900,
        ),
        entry(
          'green_ink:G:green-ink-preview',
          'green_ink',
          'Agent 007 waits for green ink to push origin:refs/heads/main in '
              'Operation G',
          'operation:G',
          {
            'page': 'green_ink',
            'operation_id': 'G',
            'request_id': 'green-ink-preview',
          },
          since: now - 420,
        ),
        entry(
          'held_brief:G:source_github--org_repo_7',
          'held_brief',
          'Brief "Resolve github item org/repo#7" is held for review in '
              'Operation G',
          'operation:G',
          {
            'page': 'briefings',
            'tab': 'held',
            'operation_id': 'G',
            'item_id': 'source_github--org_repo_7',
          },
          since: now - 3000,
        ),
        entry(
          'mission_proposal:G:proposal-preview-001',
          'mission_proposal',
          'Mission proposal "Review the role catalog" waits for a decision in '
              'Operation G',
          'operation:G',
          {
            'page': 'briefings',
            'tab': 'proposals',
            'operation_id': 'G',
            'item_id': 'proposal-preview-001',
          },
          since: now - 1200,
        ),
        entry(
          'config_refused:station-control-01:78',
          'config_refused',
          'Station station-control-01 refused a configuration (revision 78)',
          'station:station-control-01',
          {
            'page': 'stations',
            'station_id': 'station-control-01',
            'tab': 'settings',
          },
          condition: AttentionCondition.historical,
          detail:
              'configuration revision 78: the roster does not parse (the '
              'Station now runs revision 79 and reports no refusal)',
          since: now - 7200,
        ),
      ],
    );
  }

  static List<MissionProposalSummary> get _demoMissionProposals => [
    MissionProposalSummary(
      id: 'proposal-preview-001',
      operationId: 'G',
      parentMissionId: 'mission-007',
      proposerAgentId: 'coordinator-007',
      proposerRunId: 'preview-run-007',
      title: 'Review the role catalog',
      body: 'Report which roles have no qualified Agent.',
      role: 'analyst',
      tags: ['configuration', 'review'],
      priority: 2,
      createdAt: _demoNow() - 1200,
      vetting: const [],
    ),
  ];

  Future<List<MissionProposalSummary>> loadMissionProposals(
    String operationId,
  ) async {
    if (demo) return _demoMissionProposals;
    final token = accessToken;
    if (token == null) {
      throw StateError('Sign in before reviewing Mission proposals.');
    }
    final response = await _client.get(
      apiOrigin.resolve(
        '/v1/user/operations/${Uri.encodeComponent(operationId)}/mission-proposals',
      ),
      headers: {'authorization': 'Bearer $token'},
    );
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        'The gateway refused Mission proposals.',
      );
    }
    return (jsonDecode(response.body) as List<dynamic>)
        .map(
          (proposal) =>
              MissionProposalSummary.fromJson(proposal as Map<String, dynamic>),
        )
        .toList(growable: false);
  }

  Future<void> decideMissionProposal({
    required String operationId,
    required String proposalId,
    required bool approve,
  }) async {
    if (demo) {
      throw StateError('Proposal decisions are unavailable in preview.');
    }
    if (!canCreateMission(operationId)) {
      throw StateError(
        'This account cannot authorize Missions in this Operation.',
      );
    }
    final token = accessToken;
    if (token == null) {
      throw StateError('Sign in before deciding on a Mission proposal.');
    }
    final action = approve ? 'approve' : 'reject';
    final response = await _client.post(
      apiOrigin.resolve(
        '/v1/user/operations/${Uri.encodeComponent(operationId)}'
        '/mission-proposals/${Uri.encodeComponent(proposalId)}/$action',
      ),
      headers: {'authorization': 'Bearer $token'},
    );
    if (response.statusCode != (approve ? 202 : 200)) {
      throw StateError('The gateway refused the Mission proposal decision.');
    }
    await refresh();
  }

  static const _demoMissionIssues = MissionIssuesSummary(
    issues: [
      LinkedIssueSummary(
        issue: 'github:jose-pr/demo#12',
        relation: 'source',
        state: 'active',
        url: 'https://github.com/jose-pr/demo/issues/12',
        title: 'Flaky test on Tuesdays',
        issueState: 'open',
        labels: ['ai6:ready'],
        phase: 'working',
      ),
    ],
    entries: [
      IssueEntrySummary(
        id: 'preview-entry',
        kind: 'status',
        issue: 'github:jose-pr/demo#12',
        state: 'posted',
      ),
    ],
  );

  /// The document at [path], a gateway document route: Markdown with its frontmatter and the
  /// references resolved for this reader.
  Future<OoDocument> loadDocument(String path) async {
    if (demo) {
      return demoDocument(path) ??
          (throw StateError('Preview has no document there.'));
    }
    final response = await _userRequest(
      'GET',
      path,
      headers: {'accept': 'application/json'},
    );
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        'The gateway refused the document.',
      );
    }
    return OoDocument.fromJson(
      jsonDecode(utf8.decode(response.bodyBytes)) as Map<String, dynamic>,
    );
  }

  static String _operationPath(String operationId) =>
      '/v1/user/operations/${Uri.encodeComponent(operationId)}';

  Future<OoDocument> loadBriefDocument(String operationId, String missionId) =>
      loadDocument(
        '${_operationPath(operationId)}/missions/'
        '${Uri.encodeComponent(missionId)}/brief',
      );

  Future<OoDocument> loadGreenInkDocument(String operationId, String id) =>
      loadDocument(
        '${_operationPath(operationId)}/green-ink/'
        '${Uri.encodeComponent(id)}/document',
      );

  Future<OoDocument> loadHeldBriefDocument(String operationId, String key) =>
      loadDocument(
        '${_operationPath(operationId)}/held-briefs/'
        '${Uri.encodeComponent(key)}/document',
      );

  /// One Run's report as a document: its record in the frontmatter, its Agent's last message as
  /// the body (data, never instructions).
  Future<OoDocument> loadRunDocument(
    String operationId,
    String missionId,
    String runId,
  ) => loadDocument(
    '${_operationPath(operationId)}/missions/'
    '${Uri.encodeComponent(missionId)}/runs/'
    '${Uri.encodeComponent(runId)}/document',
  );

  Future<OoDocument> loadReviewsDocument(
    String operationId,
    String missionId,
  ) => loadDocument(
    '${_operationPath(operationId)}/missions/'
    '${Uri.encodeComponent(missionId)}/reviews/document',
  );

  /// A charge's report; a Station's is the charge `station:<id>`.
  Future<OoDocument> loadChargeDocument(String scope) =>
      loadDocument('/v1/user/charges/${Uri.encodeComponent(scope)}/document');

  /// Each gate's review of a Mission; none in preview.
  Future<List<MissionReviewSummary>> loadMissionReviews(
    String operationId,
    String missionId,
  ) async {
    if (demo) return const [];
    final response = await _userRequest(
      'GET',
      '/v1/user/operations/${Uri.encodeComponent(operationId)}'
          '/missions/${Uri.encodeComponent(missionId)}/reviews',
    );
    if (response.statusCode == 404) return const [];
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        'The gateway refused the reviews.',
      );
    }
    return (jsonDecode(response.body) as List<dynamic>)
        .map(
          (review) =>
              MissionReviewSummary.fromJson(review as Map<String, dynamic>),
        )
        .toList();
  }

  /// Decides over a Mission's review panel: `pass`, `redo` or `refuse`, with a reason.
  Future<void> overruleReview(
    String operationId,
    String missionId,
    String gate,
    String decision,
    String reason,
  ) async {
    if (demo) throw StateError('Deciding a review is unavailable in preview.');
    final response = await _userRequest(
      'POST',
      '/v1/user/operations/${Uri.encodeComponent(operationId)}'
          '/missions/${Uri.encodeComponent(missionId)}/reviews/'
          '${Uri.encodeComponent(gate)}/overrule',
      body: {'decision': decision, 'reason': reason},
    );
    if (response.statusCode >= 300) {
      throw GatewayRefused(
        response.statusCode,
        'The gateway refused the decision.',
      );
    }
  }

  String _missionIssuesPath(String operationId, String missionId) =>
      '/v1/user/operations/${Uri.encodeComponent(operationId)}'
      '/missions/${Uri.encodeComponent(missionId)}/issues';

  /// The issues a Mission is linked to and what it posted.
  Future<MissionIssuesSummary> loadMissionIssues(
    String operationId,
    String missionId,
  ) async {
    final key = (operationId, missionId);
    if (demo) {
      _loadedIssues[key] = [
        for (final issue in _demoMissionIssues.issues) issue.issue,
      ];
      return _demoMissionIssues;
    }
    final epoch = _searchEpoch;
    final response = await _userRequest(
      'GET',
      _missionIssuesPath(operationId, missionId),
    );
    if (epoch == _searchEpoch &&
        (response.statusCode == 403 || response.statusCode == 404)) {
      _loadedIssues.remove(key);
    }
    if (response.statusCode == 404) return const MissionIssuesSummary();
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        'The gateway refused the linked issues.',
      );
    }
    final issues = MissionIssuesSummary.fromJson(
      jsonDecode(response.body) as Map<String, dynamic>,
    );
    if (epoch == _searchEpoch) {
      _loadedIssues[key] = [for (final issue in issues.issues) issue.issue];
    }
    return issues;
  }

  Future<void> _issueWrite(
    String method,
    String path, {
    Object? body,
    required String refused,
  }) async {
    if (demo) throw StateError('Writing to issues is unavailable in preview.');
    final response = await _userRequest(method, path, body: body);
    if (response.statusCode >= 300) {
      throw GatewayRefused(response.statusCode, refused);
    }
  }

  /// Links an issue, named `TRACKER:ITEM`, to a Mission.
  Future<void> linkIssue(String operationId, String missionId, String issue) =>
      _issueWrite(
        'POST',
        _missionIssuesPath(operationId, missionId),
        body: {'issue': issue},
        refused: 'The gateway refused the link.',
      );

  Future<void> unlinkIssue(
    String operationId,
    String missionId,
    String issue,
  ) => _issueWrite(
    'DELETE',
    '${_missionIssuesPath(operationId, missionId)}/${Uri.encodeComponent(issue)}',
    refused: 'The gateway refused to unlink the issue.',
  );

  /// Accepts a link an Agent proposed.
  Future<void> acceptIssue(
    String operationId,
    String missionId,
    String issue,
  ) => _issueWrite(
    'POST',
    '${_missionIssuesPath(operationId, missionId)}/'
        '${Uri.encodeComponent(issue)}/accept',
    refused: 'The gateway refused to accept the link.',
  );

  /// Posts a comment under the Operation's identity, with this person's name in a footer.
  Future<void> commentOnIssue(
    String operationId,
    String missionId,
    String issue,
    String body,
  ) => _issueWrite(
    'POST',
    '${_missionIssuesPath(operationId, missionId)}/'
        '${Uri.encodeComponent(issue)}/comments',
    body: {'body': body},
    refused: 'The gateway refused the comment.',
  );

  Future<void> closeIssue(String operationId, String missionId, String issue) =>
      _issueWrite(
        'POST',
        '${_missionIssuesPath(operationId, missionId)}/'
            '${Uri.encodeComponent(issue)}/update',
        body: {'close': true},
        refused: 'The gateway refused to close the issue.',
      );

  /// What Agents asked to create in an Operation.
  Future<List<IssueProposalSummary>> loadIssueProposals(
    String operationId,
  ) async {
    if (demo) return const [];
    final response = await _userRequest(
      'GET',
      '/v1/user/operations/${Uri.encodeComponent(operationId)}/issue-proposals',
    );
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        'The gateway refused the issue proposals.',
      );
    }
    return (jsonDecode(response.body) as List<dynamic>)
        .map(
          (proposal) =>
              IssueProposalSummary.fromJson(proposal as Map<String, dynamic>),
        )
        .toList(growable: false);
  }

  /// Approves or rejects what an Agent asked to create.
  Future<void> decideIssueProposal(
    String operationId,
    String proposalId, {
    required bool approve,
    bool markReady = false,
  }) => _issueWrite(
    'POST',
    '/v1/user/operations/${Uri.encodeComponent(operationId)}/issue-proposals/'
        '${Uri.encodeComponent(proposalId)}/${approve ? 'approve' : 'reject'}',
    body: approve ? {'mark_ready': markReady} : const <String, Object?>{},
    refused: 'The gateway refused the decision.',
  );

  /// A link to one of the person's pages (`POST /v1/user/pages/{id}/open`): where to open it
  /// outside the app and when it stops working; with [network] `none`, a link whose page can
  /// reach nothing but its own files; with [handoff] `false`, the plain address.
  @override
  Future<PageLink> open(
    String id, {
    String? network,
    bool handoff = true,
  }) async {
    if (demo) throw StateError('Pages are unavailable in preview.');
    final response = await _userRequest(
      'POST',
      '/v1/user/pages/${Uri.encodeComponent(id)}/open',
      body: {'network': ?network, if (!handoff) 'handoff': false},
    );
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        'The gateway refused the page link.',
      );
    }
    final body = jsonDecode(response.body) as Map<String, dynamic>;
    return PageLink(
      Uri.parse(body['url'] as String),
      (body['expires_at'] as num).toDouble(),
    );
  }

  /// A live report's surface and the feeds it reads
  /// (`GET /v1/user/pages/{id}/surface`).
  @override
  Future<LiveReport> liveReport(String id) async => LiveReport.fromJson(
    await _readObject(
      '/v1/user/pages/${Uri.encodeComponent(id)}/surface',
      'the live report',
    ),
  );

  /// One feed of a live report, read by the gateway as the person
  /// (`GET /v1/user/pages/{id}/feeds/{name}`): the data, or the gateway's refusal.
  @override
  Future<FeedRead> readFeed(String id, String name) async {
    if (demo) throw StateError('Pages are unavailable in preview.');
    final response = await _userRequest(
      'GET',
      '/v1/user/pages/${Uri.encodeComponent(id)}/feeds/${Uri.encodeComponent(name)}',
    );
    final body = response.body.isEmpty ? null : jsonDecode(response.body);
    if (response.statusCode == 200 && body is Map) {
      return FeedData(body['data'], (body['at'] as num?)?.toDouble() ?? 0);
    }
    final reason = body is Map ? body['error'] : null;
    return FeedRefused(
      response.statusCode,
      reason is String ? reason : 'The gateway refused the read.',
      needsAllowing: body is Map && body['confirm'] == true,
    );
  }

  /// Lets a live report's feeds read the person's data
  /// (`POST /v1/user/pages/{id}/feeds/allow`).
  @override
  Future<void> allowFeeds(String id) async {
    if (demo) throw StateError('Pages are unavailable in preview.');
    final response = await _userRequest(
      'POST',
      '/v1/user/pages/${Uri.encodeComponent(id)}/feeds/allow',
    );
    if (response.statusCode != 204) {
      throw GatewayRefused(
        response.statusCode,
        'The gateway refused to allow the feeds.',
      );
    }
  }

  /// Keeps one of the person's pages with no expiry, or lets it expire in a day.
  @override
  Future<void> remember(String id, {required bool remember}) async {
    if (demo) throw StateError('Pages are unavailable in preview.');
    final response = await _userRequest(
      'POST',
      '/v1/user/pages/${Uri.encodeComponent(id)}/remember',
      body: {'remember': remember},
    );
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        'The gateway refused the page change.',
      );
    }
  }

  /// A JSON object from `GET path`; a refusal carries [what] was refused.
  Future<Map<String, Object?>> _readObject(String path, String what) async {
    if (demo) throw StateError('$what is unavailable in preview.');
    final response = await _userRequest('GET', path);
    if (response.statusCode != 200) {
      throw GatewayRefused(response.statusCode, 'The gateway refused $what.');
    }
    return (jsonDecode(response.body) as Map<String, dynamic>)
        .cast<String, Object?>();
  }

  @override
  Future<Map<String, Object?>> runContext(String operation, String run) =>
      _readObject(
        '/v1/user/operations/${Uri.encodeComponent(operation)}/runs/'
            '${Uri.encodeComponent(run)}/context',
        "the Run's context",
      );

  @override
  Future<Map<String, Object?>> conversationLog(
    String conversation,
  ) => _readObject(
    '/v1/user/assistant/conversations/${Uri.encodeComponent(conversation)}/log',
    "the conversation's log",
  );

  /// What the composer offers after `/` (`GET /v1/user/moneypenny/commands`), with the
  /// harness commands of [conversation] when it is named.
  @override
  Future<List<ChatCommand>> load({String? conversation}) async {
    final query = conversation == null
        ? ''
        : '?conversation=${Uri.encodeQueryComponent(conversation)}';
    final response = await _userRequest(
      'GET',
      '/v1/user/moneypenny/commands$query',
    );
    if (response.statusCode != 200) {
      throw StateError('The gateway refused her commands.');
    }
    final body = jsonDecode(utf8.decode(response.bodyBytes));
    return [
      for (final command
          in (body is Map ? body['commands'] : null) as List? ?? const [])
        ?ChatCommand.fromJson(command),
    ];
  }

  /// An image of the person's conversations with Moneypenny, by its digest
  /// (`GET /v1/user/moneypenny/images/{sha256}`); `null` once it is no longer kept.
  Future<Uint8List?> conversationImage(String sha256) async {
    final response = await _userRequest(
      'GET',
      '/v1/user/moneypenny/images/${Uri.encodeComponent(sha256)}',
    );
    return response.statusCode == 200 ? response.bodyBytes : null;
  }

  @override
  Future<Map<String, Object?>> conversationContext(
    String conversation,
  ) => _readObject(
    '/v1/user/assistant/conversations/${Uri.encodeComponent(conversation)}/context',
    "the conversation's context",
  );

  @override
  Future<List<Map<String, Object?>>> conversations({
    String? person,
    bool everyone = false,
  }) async {
    final query = everyone
        ? '?everyone=true'
        : person == null
        ? ''
        : '?person=${Uri.encodeQueryComponent(person)}';
    final listed = await _readObject(
      '/v1/user/assistant/conversations$query',
      'the list of conversations',
    );
    return [
      for (final conversation in listed['conversations'] as List<dynamic>)
        (conversation as Map<String, dynamic>).cast<String, Object?>(),
    ];
  }

  /// The person's own pages, then those shared with them (`GET /v1/user/pages`).
  @override
  Future<List<Map<String, Object?>>> list() async {
    if (demo) throw StateError('Pages are unavailable in preview.');
    final response = await _userRequest('GET', '/v1/user/pages');
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        'The gateway refused the list of pages.',
      );
    }
    return [
      for (final page in jsonDecode(response.body) as List<dynamic>)
        (page as Map<String, dynamic>).cast<String, Object?>(),
    ];
  }

  /// Shares one of the person's pages with [subjects] (`PUT /v1/user/pages/{id}/shares`); a
  /// refusal carries the gateway's reason.
  @override
  Future<List<String>> share(String id, List<String> subjects) async {
    if (demo) throw StateError('Pages are unavailable in preview.');
    final response = await _userRequest(
      'PUT',
      '/v1/user/pages/${Uri.encodeComponent(id)}/shares',
      body: {'subjects': subjects},
    );
    final body = response.body.isEmpty ? null : jsonDecode(response.body);
    if (response.statusCode != 200) {
      final reason = body is Map ? body['error'] : null;
      throw GatewayRefused(
        response.statusCode,
        reason is String ? reason : 'The gateway refused to share the page.',
      );
    }
    return [
      for (final share in ((body as Map)['shares'] as List?) ?? const [])
        '$share',
    ];
  }

  /// Gives one of the person's pages a public link, or takes it away
  /// (`PUT /v1/user/pages/{id}/public`); a refusal carries the gateway's reason.
  @override
  Future<String?> setPublic(String id, {required bool on}) async {
    if (demo) throw StateError('Pages are unavailable in preview.');
    final response = await _userRequest(
      'PUT',
      '/v1/user/pages/${Uri.encodeComponent(id)}/public',
      body: {'on': on},
    );
    final body = response.body.isEmpty ? null : jsonDecode(response.body);
    if (response.statusCode != 200) {
      final reason = body is Map ? body['error'] : null;
      throw GatewayRefused(
        response.statusCode,
        reason is String ? reason : 'The gateway refused the public link.',
      );
    }
    return (body as Map)['public_url'] as String?;
  }

  /// The app's link to one of the pages (`#/pages?page_id=ID` on the app's own origin, where
  /// the reverse proxy serves both the app and the API).
  @override
  Uri appLink(String id) => Uri(
    scheme: apiOrigin.scheme,
    host: apiOrigin.host,
    port: apiOrigin.hasPort ? apiOrigin.port : null,
    path: '/',
    fragment: const OoRoute(OoPage.pages).withField('page_id', id).location,
  );

  /// Deletes one of the person's pages.
  @override
  Future<void> delete(String id) async {
    if (demo) throw StateError('Pages are unavailable in preview.');
    final response = await _userRequest(
      'DELETE',
      '/v1/user/pages/${Uri.encodeComponent(id)}',
    );
    if (response.statusCode != 204) {
      throw GatewayRefused(
        response.statusCode,
        'The gateway refused to delete the page.',
      );
    }
  }

  /// The briefs vetting holds in an Operation, oldest first.
  Future<List<HeldBriefSummary>> loadHeldBriefs(String operationId) async {
    if (demo) return _demoHeldBriefs(operationId);
    final response = await _userRequest(
      'GET',
      '/v1/user/operations/${Uri.encodeComponent(operationId)}/held-briefs',
    );
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        'The gateway refused the held briefs.',
      );
    }
    return [
      for (final held in jsonDecode(response.body) as List<dynamic>)
        HeldBriefSummary.fromJson(held as Map<String, dynamic>),
    ];
  }

  /// The scopes whose Reports this account may read: its Operations (`mission.read`), its
  /// Stations (`station.read`) and M's own (`station.read` on `config:reports`).
  List<String> get reportScopes => [
    for (final operation in _operationsWith('mission.read'))
      'operation:$operation',
    for (final station in userSession?.stations ?? const <UserStationAccess>[])
      if (station.actions.contains('station.read'))
        'station:${station.stationId}',
    if (demo || (userSession?.reports.contains('station.read') ?? false)) 'm',
  ];

  /// Where this person keeps what is known: their own memory, everyone's, and each Operation
  /// they read. The first is where a new entry starts.
  List<String> get knowledgeScopes => [
    if (userSession?.personId case final person?) 'person:$person',
    'global',
    for (final operation in _operationsWith('mission.read'))
      'operation:$operation',
  ];

  /// Whether this account may assess or reopen a Report of [scope]: `mission.control` on an
  /// Operation, `station.configure` on a Station or on M's own.
  bool controlsReports(String scope) {
    if (demo) return true;
    if (scope == 'm') {
      return userSession?.reports.contains('station.configure') ?? false;
    }
    if (scope.startsWith('operation:')) {
      return _operationsWith('mission.control')
          .contains(scope.substring('operation:'.length));
    }
    if (scope.startsWith('station:')) {
      final id = scope.substring('station:'.length);
      return userSession?.stations.any(
            (station) =>
                station.stationId == id &&
                station.actions.contains('station.configure'),
          ) ??
          false;
    }
    return false;
  }

  /// What a Reports call says when the gateway refuses: its own words, else [fallback].
  GatewayRefused _reportsRefused(http.Response response, String fallback) {
    try {
      final body = jsonDecode(response.body);
      if (body is Map<String, dynamic> && body['error'] is String) {
        final report = body['report'];
        final marks = report is Map<String, dynamic>
            ? [
                if (report['classification'] case final String level) level,
                if (report['handling'] case final String handling) handling,
                ...(report['compartments'] as List<dynamic>? ?? const [])
                    .cast<String>(),
              ]
            : const <String>[];
        return GatewayRefused(
          response.statusCode,
          marks.isEmpty
              ? body['error'] as String
              : '${body['error']} Its markings: ${marks.join(', ')}.',
        );
      }
    } on FormatException {
      // The fallback says it.
    }
    return GatewayRefused(response.statusCode, fallback);
  }

  Future<Map<String, dynamic>> _reportsCall(
    String method,
    String path,
    String what, {
    Object? body,
  }) async {
    final response = await _userRequest(method, path, body: body);
    if (response.statusCode < 200 || response.statusCode >= 300) {
      throw _reportsRefused(response, 'The gateway refused $what.');
    }
    return jsonDecode(response.body) as Map<String, dynamic>;
  }

  /// Every charge this account may see: its Run's state, who keeps it and where it runs.
  Future<List<ChargeSummary>> loadCharges() async {
    if (demo) return _demoCharges;
    final epoch = _searchEpoch;
    final response = await _userRequest('GET', '/v1/user/charges');
    if (response.statusCode != 200) {
      if (epoch == _searchEpoch && response.statusCode == 403) {
        _loadedCharges = const [];
      }
      throw GatewayRefused(
        response.statusCode,
        'The gateway refused the Charges list.',
      );
    }
    final charges = [
      for (final charge in jsonDecode(response.body) as List<dynamic>)
        ChargeSummary.fromJson(charge as Map<String, dynamic>),
    ];
    if (epoch == _searchEpoch) _loadedCharges = List.unmodifiable(charges);
    return charges;
  }

  /// One charge with its logbook, for a person who may converse with it.
  Future<ChargeSummary> loadCharge(String scope) async {
    if (demo) {
      return _demoCharges.firstWhere((charge) => charge.scope == scope);
    }
    final response = await _userRequest(
      'GET',
      '/v1/user/charges/${Uri.encodeComponent(scope)}',
    );
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        'The gateway refused the logbook of $scope.',
      );
    }
    return ChargeSummary.fromJson(
      jsonDecode(response.body) as Map<String, dynamic>,
    );
  }

  /// Asks the Station that holds the charge [scope] to run its next turn now. Answers what the
  /// gateway says came of it: `requested`, `pending` (a wake already waits) or `running` (a turn
  /// is under way and no second one was asked for).
  Future<String> wakeCharge(String scope) async {
    if (demo) return 'requested';
    final response = await _userRequest(
      'POST',
      '/v1/user/charges/${Uri.encodeComponent(scope)}/wake',
    );
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        response.statusCode == 403
            ? 'Running a charge now needs charge.converse and its control.'
            : 'The gateway refused to wake $scope.',
      );
    }
    return (jsonDecode(response.body) as Map<String, dynamic>)['state']
            as String? ??
        'requested';
  }

  /// Asks the Station that holds the charge [scope] to end its standing Run and take its next
  /// turn in a fresh one with its logbook. Answers what the gateway says: `requested` or `pending`
  /// (a restart already waits). A turn under way is never cut.
  Future<String> restartCharge(String scope) async {
    if (demo) return 'requested';
    final response = await _userRequest(
      'POST',
      '/v1/user/charges/${Uri.encodeComponent(scope)}/restart',
    );
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        response.statusCode == 403
            ? 'Restarting a charge needs charge.converse and its control.'
            : 'The gateway refused to restart $scope.',
      );
    }
    return (jsonDecode(response.body) as Map<String, dynamic>)['state']
            as String? ??
        'requested';
  }

  static const _demoCharges = [
    ChargeSummary(
      scope: 'm',
      agent: 'M',
      handler: 'claude',
      held: true,
      turnsLastHour: 2,
      canConverse: false,
      canInterrupt: false,
      station: 'station-control-01',
    ),
  ];

  /// Every Report of every scope this account reads.
  Future<ReportsListing> loadReports() async {
    if (demo) return _demoReports;
    final epoch = _searchEpoch;
    final sweep = await _sweep<ReportsRead>(
      [
        ...reportScopes,
        // What everyone knows, and what is known of this person: read by whoever signs in.
        'global',
        if (userSession?.personId case final person?) 'person:$person',
      ],
      (scope) async => [
        ReportsRead.fromJson(
          await _reportsCall(
            'GET',
            '/v1/reports?scope=${Uri.encodeQueryComponent(scope)}',
            'the Reports of $scope',
          ),
        ),
      ],
    );
    // What is known in the Operations read through a compartment, and the guides shipped with
    // the build, are found by a search of every scope; a Report the scopes gave is kept as it is.
    final found = await _sweep<ReportsRead>(
      knowledgeKinds,
      (kind) async => [
        ReportsRead.fromJson(
          await _reportsCall(
            'GET',
            '/v1/reports?words=&kind=${Uri.encodeQueryComponent(kind)}',
            'what is known as $kind',
          ),
        ),
      ],
    );
    final reports = <String, ReportSummary>{
      for (final read in [...found.items, ...sweep.items])
        for (final report in read.reports) report.id: report,
    };
    final first = sweep.items.firstOrNull;
    final listing = ReportsListing(
      reports: [
        for (final read in sweep.items)
          for (final report in read.reports) ?reports.remove(report.id),
        ...reports.values,
      ],
      priorities: first?.priorities ?? const [],
      classifications: first?.classifications ?? const [],
      handlings: first?.handlings ?? const [],
      unread: {...sweep.unread, ...found.unread},
      refused: sweep.refused,
    );
    if (epoch == _searchEpoch) {
      _loadedReports = List.unmodifiable(listing.reports);
    }
    return listing;
  }

  /// The Reports tied to a Mission, by its UID.
  Future<ReportsRead> loadMissionReports(String missionId) async {
    if (demo) {
      return ReportsRead(
        reports: [
          for (final report in _demoReports.reports)
            if (report.missions.contains(missionId)) report,
        ],
        priorities: _demoReports.priorities,
      );
    }
    return ReportsRead.fromJson(
      await _reportsCall(
        'GET',
        '/v1/reports?mission=${Uri.encodeQueryComponent(missionId)}',
        'the Reports of this Mission',
      ),
    );
  }

  /// One Report as far as this account may see it.
  Future<ReportSummary> loadReport(String id) async {
    if (demo) {
      return _demoReports.reports.firstWhere(
        (report) => report.id == id,
        orElse: () => throw const GatewayRefused(404, 'No such report.'),
      );
    }
    return ReportSummary.fromJson(
      await _reportsCall(
        'GET',
        '/v1/reports/${Uri.encodeComponent(id)}',
        'the report',
      ),
    );
  }

  /// Assesses an open Report; [body] is the PUT's own (`assessment`, `reason` and what that
  /// assessment takes). Answers the Report as it is now.
  Future<ReportSummary> assessReport(
    String id,
    Map<String, Object?> body,
  ) async {
    if (demo) throw StateError('Assessing a report is unavailable in preview.');
    return ReportSummary.fromJson(
      await _reportsCall(
        'PUT',
        '/v1/reports/${Uri.encodeComponent(id)}/assessment',
        'the assessment',
        body: body,
      ),
    );
  }

  /// Opens an assessed or closed Report again, for [reason].
  Future<ReportSummary> reopenReport(String id, String reason) async {
    if (demo) throw StateError('Reopening a report is unavailable in preview.');
    return ReportSummary.fromJson(
      await _reportsCall(
        'POST',
        '/v1/reports/${Uri.encodeComponent(id)}/reopen',
        'reopening the report',
        body: {'reason': reason},
      ),
    );
  }

  /// A source's reliability, how it was earned and the closed Reports behind it.
  Future<ReportSourceStanding> loadReportSource(String key) async => demo
      ? ReportSourceStanding(
          source: key,
          reliability: 'F',
          rated: false,
          counted: 0,
          confirmed: 0,
          minReports: 5,
          counts: const [],
          confirms: const [],
          bands: const [],
          reports: const [],
        )
      : ReportSourceStanding.fromJson(
          await _reportsCall(
            'GET',
            '/v1/reports/sources/${Uri.encodeComponent(key)}',
            'the source',
          ),
        );

  static final _demoReports = ReportsListing(
    reports: [
      ReportSummary.fromJson(const {
        'id': 'preview-report-001',
        'scope': 'operation:G',
        'sight': 'content',
        'kind': 'finding',
        'severity': 'warning',
        'state': 'open',
        'priority': 'high',
        'untrusted': true,
        'title': 'The release notes name an old version',
        'text': 'The notes in docs/release.md still say 0.3.',
        'filer': {
          'type': 'agent',
          'agent': '007',
          'run': 'run-1',
          'mission': 'mission-007',
        },
        'source': 'agent:007',
        'reliability': 'F',
        'links': [
          {'kind': 'mission', 'id': 'mission-007'},
        ],
        'created': 1700000000.0,
        'updated': 1700000000.0,
      }),
    ],
    priorities: const ['critical', 'high', 'normal', 'low'],
    classifications: const ['unclassified', 'restricted', 'confidential'],
  );

  /// Reads one list from each of [operations]; counts the Operations the gateway refused
  /// (403) and those that failed otherwise.
  Future<_Sweep<T>> _sweep<T>(
    List<String> operations,
    Future<List<T>> Function(String operationId) load,
  ) async {
    var refused = 0;
    final unread = <String, String>{};
    final lists = await Future.wait([
      for (final operation in operations)
        load(operation).catchError((Object error) {
          if (error is GatewayRefused && error.statusCode == 403) {
            refused++;
          } else {
            unread[operation] = _unreadWhy(error);
          }
          return <T>[];
        }),
    ]);
    return _Sweep(
      [for (final list in lists) ...list],
      operations.length,
      refused,
      unread,
    );
  }

  /// Settles [source] from what its [sweep] gave: live, or not asked, or refused everywhere
  /// (no access, its data gone), or stale.
  List<T> _settle<T>(BoardSource source, _Sweep<T> sweep, List<T> current) {
    final answered = sweep.asked - sweep.refused - sweep.failed;
    if (sweep.asked == 0 || answered > 0) {
      // Some answered: show them, and name the Operations that did not.
      _live(source);
      if (sweep.unread.isEmpty) {
        _unread.remove(source);
      } else {
        _unread[source] = sweep.unread;
      }
      return sweep.items;
    }
    _unread.remove(source);
    if (sweep.failed == 0) {
      _failed(source, forbidden: true);
      return const [];
    }
    _failed(source);
    return current;
  }

  /// The Mission proposals in every Operation where this account may decide them.
  Future<_Sweep<MissionProposalSummary>> _loadAllProposals() =>
      _sweep(proposalOperations, loadMissionProposals);

  static List<HeldBriefSummary> _demoHeldBriefs(String operationId) => [
    HeldBriefSummary(
      key: 'source_github--org_repo_7',
      operationId: operationId,
      title: 'Resolve github item org/repo#7',
      body:
          '# Crash on save\n\nThe app crashes when saving. Tracked as OPS-12 and '
          'acme/demo#12, continuing mission-007.',
      source: 'source:github',
      url: 'https://github.com/org/repo/issues/7',
      findings: const [
        VettingFinding(
          kind: 'duplicate',
          detail: 'the same URL as other work',
          related: 'mission-007',
        ),
      ],
      heldAt: _demoNow() - 3000,
    ),
  ];

  /// Releases a held brief to the queue, or refuses it with an optional reason.
  Future<void> decideHeldBrief({
    required String operationId,
    required String key,
    required bool release,
    String? reason,
  }) async {
    if (demo) {
      throw StateError('Held brief decisions are unavailable in preview.');
    }
    final response = await _userRequest(
      'POST',
      '/v1/user/operations/${Uri.encodeComponent(operationId)}'
          '/held-briefs/${Uri.encodeComponent(key)}/'
          '${release ? 'release' : 'refuse'}',
      body: release ? null : {'reason': ?reason},
    );
    switch (response.statusCode) {
      case 200:
        await refresh();
      case 403:
        throw StateError(
          'Your account lacks mission.create in this Operation.',
        );
      case 404:
        throw StateError('The brief is no longer held.');
      default:
        throw StateError('The gateway refused the held brief decision.');
    }
  }

  /// Operations whose activity timeline this account may read (`audit.read`).
  List<String> get timelineOperations =>
      (userSession?.operations
                .where((operation) => operation.actions.contains('audit.read'))
                .map((operation) => operation.operationId)
                .toList() ??
            <String>[])
        ..sort();

  /// One page of an Operation's activity timeline, newest first.
  Future<TimelinePageSummary> loadTimeline({
    required String operationId,
    String? missionId,
    String? cursor,
    int? limit,
  }) async {
    if (demo) {
      return TimelinePageSummary(
        items:
            [
                  TimelineItemSummary(
                    id: 'event:preview-2',
                    at: _demoNow() - 90,
                    kind: 'control',
                    action: 'resume.applied',
                    operationId: operationId,
                    stationId: 'station-control-01',
                    missionId: 'mission-007',
                    actor: 'operator-007',
                    detail: const {'state': 'working'},
                  ),
                  TimelineItemSummary(
                    id: 'event:preview-1',
                    at: _demoNow() - 150,
                    kind: 'lifecycle',
                    action: 'blocked',
                    operationId: operationId,
                    stationId: 'station-control-01',
                    missionId: 'mission-007',
                    runId: 'preview-run-008',
                  ),
                ]
                .where(
                  (item) => missionId == null || item.missionId == missionId,
                )
                .toList(growable: false),
      );
    }
    final token = accessToken;
    if (token == null) throw StateError('Sign in before viewing the timeline.');
    final http.Response response;
    try {
      response = await _client.get(
        apiOrigin
            .resolve(
              '/v1/user/operations/${Uri.encodeComponent(operationId)}/timeline',
            )
            .replace(
              queryParameters: {
                'limit': '${limit ?? limits.pages.timeline}',
                'mission': ?missionId,
                'cursor': ?cursor,
              },
            ),
        headers: {'authorization': 'Bearer $token'},
      );
    } on Object {
      _failed(BoardSource.timeline);
      rethrow;
    }
    if (response.statusCode != 200) {
      _failed(BoardSource.timeline, forbidden: response.statusCode == 403);
      throw _readRefused(response.statusCode, 'the Operation timeline');
    }
    _live(BoardSource.timeline);
    return TimelinePageSummary.fromJson(
      jsonDecode(response.body) as Map<String, dynamic>,
    );
  }

  /// Operations whose Sleepers this account may read (`mission.read`).
  List<String> get sleeperOperations => _operationsWith('mission.read');

  /// Operations whose Sleepers this account may authorize, revoke, stop and run (`mission.control`).
  List<String> get sleeperControlOperations =>
      _operationsWith('mission.control');

  /// The Sleepers of an Operation: what starts each, when it fires next, its last window and
  /// whether its current definition is authorized.
  Future<List<SleeperSummary>> loadSleepers(String operationId) async {
    if (demo) return _demoSleepers;
    final token = accessToken;
    if (token == null) throw StateError('Sign in before viewing Sleepers.');
    final response = await _client.get(
      apiOrigin.resolve(
        '/v1/user/operations/${Uri.encodeComponent(operationId)}/sleepers',
      ),
      headers: {'authorization': 'Bearer $token'},
    );
    if (response.statusCode != 200) {
      throw _readRefused(response.statusCode, 'the Sleepers');
    }
    final list = jsonDecode(response.body) as Map<String, dynamic>;
    return [
      for (final sleeper in list['sleepers'] as List<dynamic>)
        SleeperSummary.fromJson(sleeper as Map<String, dynamic>),
    ];
  }

  /// Sends a verb (`authorize`, `revoke`, `disable`, `enable` or `fire`) for a Sleeper and
  /// returns what to tell the person. A refusal throws [GatewayRefused] with the gateway's
  /// own words.
  Future<String> sleeperVerb(
    String operationId,
    String name,
    String verb, {
    bool supersede = false,
  }) async {
    if (demo) return 'Preview: nothing was changed.';
    final response = await _userRequest(
      'POST',
      '/v1/user/operations/${Uri.encodeComponent(operationId)}'
          '/sleepers/${Uri.encodeComponent(name)}/$verb',
      body: verb == 'fire' ? {'supersede': supersede} : null,
    );
    if (response.statusCode != 200 && response.statusCode != 202) {
      String? words;
      try {
        words =
            (jsonDecode(response.body) as Map<String, dynamic>)['error']
                as String?;
      } on Object {
        words = null;
      }
      throw GatewayRefused(
        response.statusCode,
        words ??
            'The gateway refused to $verb $name (HTTP ${response.statusCode}).',
      );
    }
    final answer = jsonDecode(response.body) as Map<String, dynamic>;
    return switch (answer['state']) {
      'fired' => 'Queued $name now as window ${answer['window']}.',
      'waiting' =>
        'Superseding the Run in flight; $name runs as window '
            '${answer['window']} once it is out of the way.',
      final String state => '$name is $state.',
      _ => 'Done.',
    };
  }

  /// What the preview shows of Sleepers.
  static final _demoSleepers = [
    SleeperSummary(
      name: 'nightly-deps',
      title: 'Update the lockfile and open a branch',
      trigger: 'schedule',
      schedule: '0 3 * * *',
      role: 'maintenance',
      authorization: 'authorized',
      authorizedBy: 'operator',
      nextWindow: 1_798_081_200,
      last: const SleeperLast(
        window: '20261124T0300Z',
        firedAt: 1_797_994_800,
        missionId: 'mission-007',
        handle: 'G-nightly-deps-1',
        state: 'done',
      ),
    ),
    SleeperSummary(
      name: 'weekly-audit',
      title: 'Review access and report what changed',
      trigger: 'schedule',
      schedule: '30 6 * * 1',
      agent: '007',
      standing: true,
      resume: true,
      authorization: 'authorized',
      authorizedBy: 'operator',
      nextWindow: 1_798_266_600,
      last: const SleeperLast(
        window: '20261123T0630Z',
        firedAt: 1_797_921_000,
        missionId: 'mission-008',
        handle: 'G-weekly-audit-1',
        state: 'claimed',
      ),
    ),
    const SleeperSummary(
      name: 'ci-failures',
      title: 'Look into a failed check',
      trigger: 'event',
      on: 'source:github:check_failed',
      role: 'maintenance',
      authorization: 'changed',
      authorizedBy: 'operator',
    ),
    SleeperSummary(
      name: 'tidy-branches',
      title: 'Delete merged branches',
      trigger: 'schedule',
      schedule: '*/30 * * * *',
      enabled: false,
      authorization: 'authorized',
      authorizedBy: 'operator',
      nextWindow: 1_798_000_000,
    ),
  ];

  /// Operations whose account pools this account may read (`pool.read`).
  List<String> get poolOperations => _operationsWith('pool.read');

  /// Operations whose pool accounts' logins this account may change (`pool.manage`).
  List<String> get poolManageOperations => _operationsWith('pool.manage');

  /// Asks the gateway to change an account's login in [operationId]; returns what to tell the
  /// person. Only the status of a refusal is reported, never a body.
  Future<String> changePoolLogin(
    String operationId,
    String pool,
    String account,
    PoolLoginChange change,
  ) async {
    if (demo) return 'Preview: no login was changed.';
    final token = accessToken;
    if (token == null) throw StateError('Sign in before changing a login.');
    final login =
        '/v1/user/operations/${Uri.encodeComponent(operationId)}/pools/'
        '${Uri.encodeComponent(pool)}/${Uri.encodeComponent(account)}/login';
    final headers = {'authorization': 'Bearer $token'};
    final http.Response response;
    final String done;
    switch (change) {
      case PoolLoginAddStation(:final station):
        response = await _client.post(
          apiOrigin.resolve('$login/stations'),
          headers: {...headers, 'content-type': 'application/json'},
          body: jsonEncode({'station': station}),
        );
        done =
            'Asked a Station holding the login to seal it to $station at its next check-in.';
      case PoolLoginRemoveStation(:final station):
        response = await _client.delete(
          apiOrigin.resolve('$login/stations/${Uri.encodeComponent(station)}'),
          headers: headers,
        );
        done =
            'Asked a Station holding the login to stop sealing it to $station.';
      case PoolLoginForget(:final signOut):
        response = await _client.delete(
          apiOrigin
              .resolve(login)
              .replace(
                queryParameters: signOut ? const {'sign_out': 'true'} : null,
              ),
          headers: headers,
        );
        done = signOut
            ? 'Asked a Station holding the login to sign it out at the provider and forget it.'
            : 'The login was forgotten.';
    }
    return switch (response.statusCode) {
      200 || 202 || 204 => done,
      403 => 'This account may not change that login (HTTP 403).',
      404 => 'No such account or login (HTTP 404).',
      final status => 'The gateway refused the change (HTTP $status).',
    };
  }

  /// Asks the gateway to read an account's usage from its provider now, and says what came of it.
  /// A reading made a moment ago is reused. Only the status of a refusal is reported, never a body.
  Future<String> readPoolUsage(
    String operationId,
    String pool,
    String account,
  ) async {
    if (demo) return 'Preview: no usage was read.';
    final token = accessToken;
    if (token == null) throw StateError('Sign in before reading usage.');
    final response = await _client.post(
      apiOrigin.resolve(
        '/v1/user/operations/${Uri.encodeComponent(operationId)}/pools/'
        '${Uri.encodeComponent(pool)}/${Uri.encodeComponent(account)}/usage',
      ),
      headers: {'authorization': 'Bearer $token'},
    );
    return switch (response.statusCode) {
      200 || 202 => _usageOutcome(response),
      403 => 'This account may not read that usage (HTTP 403).',
      404 => 'No such account (HTTP 404).',
      final status => 'The gateway refused the request (HTTP $status).',
    };
  }

  /// What a Station answered to a request for usage, from the board entry the gateway returned.
  String _usageOutcome(http.Response response) {
    try {
      final read =
          (jsonDecode(response.body) as Map<String, dynamic>)['usage_read'];
      if (read is Map<String, dynamic>) {
        final result = read['result'];
        if (read['answered_at'] != null && result is String) {
          return 'Usage: $result.';
        }
      }
    } on Object {
      // The board shows the request either way.
    }
    return 'Asked a Station holding the account to read its usage; the board shows it when one answers.';
  }

  /// Whether the person may see any charge: M's (`config.read` on charges), an Operation's
  /// (`mission.read`) or a Station's (`station.read`), or may converse with one.
  bool get canOpenCharges =>
      demo ||
      (userSession?.config['charges']?.contains('config.read') ?? false) ||
      (userSession?.operations.any(
            (operation) =>
                operation.actions.contains('mission.read') ||
                operation.actions.contains('charge.converse'),
          ) ??
          false) ||
      (userSession?.stations.any(
            (station) =>
                station.actions.contains('station.read') ||
                station.actions.contains('charge.converse'),
          ) ??
          false);

  /// Whether Moneypenny is on this deployment, once the profile has said so.
  bool get moneypennyServed => demo || (userSession?.moneypenny ?? false);

  /// Whether the person holds `assistant.own_agent` to create a link code and confirm
  /// pending links.
  @override
  bool get canOwnAgent => demo || globalActions.contains('assistant.own_agent');

  bool _agentLinksForbidden = false;

  /// Whether `GET /v1/user/assistant/agent-links` answered 403 for this sign-in.
  bool get agentLinksForbidden => !demo && _agentLinksForbidden;

  List<AgentLink> _demoAgentLinks = const [];

  String _gatewayErrorMessage(http.Response response, String fallback) {
    try {
      final body = jsonDecode(response.body);
      if (body is Map<String, dynamic> && body['error'] is String) {
        return body['error'] as String;
      }
    } on FormatException {
      final text = response.body.trim();
      if (text.isNotEmpty && text.length < 512) return text;
    }
    return fallback;
  }

  /// The person's own-agent links (`GET /v1/user/assistant/agent-links`), oldest first.
  @override
  Future<List<AgentLink>> loadAgentLinks() async {
    if (demo) return List<AgentLink>.unmodifiable(_demoAgentLinks);
    final epoch = _searchEpoch;
    final response = await _userRequest(
      'GET',
      '/v1/user/assistant/agent-links',
    );
    if (response.statusCode == 403) {
      if (epoch == _searchEpoch && !_agentLinksForbidden) {
        _agentLinksForbidden = true;
        notifyListeners();
      }
      throw GatewayRefused(
        403,
        _gatewayErrorMessage(
          response,
          'Your account may not list agent links.',
        ),
      );
    }
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        _gatewayErrorMessage(
          response,
          'The gateway refused the list of agent links.',
        ),
      );
    }
    if (epoch == _searchEpoch && _agentLinksForbidden) {
      _agentLinksForbidden = false;
      notifyListeners();
    }
    final body = jsonDecode(response.body) as Map<String, dynamic>;
    return [
      for (final raw in (body['links'] as List<dynamic>? ?? const []))
        AgentLink.fromJson(raw as Map<String, dynamic>),
    ];
  }

  /// Creates a one-time code to bind a relay (`POST /v1/user/assistant/agent-links`).
  @override
  Future<AgentLinkCode> createAgentLinkCode() async {
    if (demo) {
      return AgentLinkCode(
        code: 'demo-one-time-code-not-real',
        expiresAt: _demoNow() + 300,
        gatewayPeerId: 'sha256:0000000000000000000000000000000000000000000000000000000000000000',
      );
    }
    final response = await _userRequest(
      'POST',
      '/v1/user/assistant/agent-links',
    );
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        _gatewayErrorMessage(
          response,
          'The gateway refused to create a link code.',
        ),
      );
    }
    return AgentLinkCode.fromJson(
      jsonDecode(response.body) as Map<String, dynamic>,
    );
  }

  /// Confirms a pending link (`POST /v1/user/assistant/agent-links/{id}/confirm`).
  @override
  Future<AgentLink> confirmAgentLink(String linkId) async {
    if (demo) {
      final now = _demoNow();
      AgentLink? confirmed;
      _demoAgentLinks = [
        for (final link in _demoAgentLinks)
          if (link.linkId == linkId)
            confirmed = AgentLink(
              linkId: link.linkId,
              personId: link.personId,
              label: link.label,
              peerId: link.peerId,
              createdAt: link.createdAt,
              pending: false,
              confirmedAt: link.confirmedAt ?? now,
              lastSeen: link.lastSeen,
              revokedAt: link.revokedAt,
              connected: link.connected,
              tools: link.tools,
            )
          else
            link,
      ];
      return confirmed ??
          (throw StateError('Agent link $linkId was not found.'));
    }
    final response = await _userRequest(
      'POST',
      '/v1/user/assistant/agent-links/${Uri.encodeComponent(linkId)}/confirm',
    );
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        _gatewayErrorMessage(
          response,
          'The gateway refused to confirm the link.',
        ),
      );
    }
    return AgentLink.fromJson(
      jsonDecode(response.body) as Map<String, dynamic>,
    );
  }

  /// Revokes a link (`DELETE /v1/user/assistant/agent-links/{id}`).
  @override
  Future<void> revokeAgentLink(String linkId) async {
    if (demo) {
      final now = _demoNow();
      _demoAgentLinks = [
        for (final link in _demoAgentLinks)
          if (link.linkId == linkId)
            AgentLink(
              linkId: link.linkId,
              personId: link.personId,
              label: link.label,
              peerId: link.peerId,
              createdAt: link.createdAt,
              pending: link.pending,
              confirmedAt: link.confirmedAt,
              lastSeen: link.lastSeen,
              revokedAt: link.revokedAt ?? now,
              connected: false,
              tools: false,
            )
          else
            link,
      ];
      return;
    }
    final response = await _userRequest(
      'DELETE',
      '/v1/user/assistant/agent-links/${Uri.encodeComponent(linkId)}',
    );
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        _gatewayErrorMessage(
          response,
          'The gateway refused to disconnect the link.',
        ),
      );
    }
  }

  /// A tool token bound to [conversation] for an agent the page speaks to itself
  /// (`POST /v1/user/assistant/mcp-tokens`): never the sign-in bearer.
  @override
  Future<McpGrant> mintMcpToken(String conversation) async {
    if (demo) {
      return McpGrant(
        id: 'demo-token',
        token: 'demo-token-not-real',
        expiresAt: _demoNow() + 300,
        url: apiOrigin.resolve('/v1/moneypenny/mcp').toString(),
      );
    }
    final response = await _userRequest(
      'POST',
      '/v1/user/assistant/mcp-tokens',
      body: {'conversation': conversation},
    );
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        _gatewayErrorMessage(
          response,
          'The gateway refused to give the agent a tool token.',
        ),
      );
    }
    return McpGrant.fromJson(jsonDecode(response.body) as Map<String, dynamic>);
  }

  /// Withdraws a token (`DELETE /v1/user/assistant/mcp-tokens/{id}`).
  @override
  Future<void> revokeMcpToken(String id) async {
    if (demo) return;
    final response = await _userRequest(
      'DELETE',
      '/v1/user/assistant/mcp-tokens/${Uri.encodeComponent(id)}',
    );
    if (response.statusCode != 200 && response.statusCode != 404) {
      throw GatewayRefused(
        response.statusCode,
        _gatewayErrorMessage(response, 'The token could not be withdrawn.'),
      );
    }
  }

  /// Whether the person may read the roster every Station reads.
  bool get canReadRoster =>
      demo || (userSession?.roster.contains('roster.read') ?? false);

  /// Whether the person may edit it.
  bool get canManageRoster =>
      !demo && (userSession?.roster.contains('roster.manage') ?? false);

  /// Whether the person may list the records of the roster route kind [kind]: a configuration
  /// family (`charges`) by `config.read` on it, any other kind by `roster.read`.
  bool canReadRecords(String kind) => rosterConfigKinds.contains(kind)
      ? demo || (userSession?.config[kind]?.contains('config.read') ?? false)
      : canReadRoster;

  /// Whether the person may edit the records of [kind].
  bool canManageRecords(String kind) => rosterConfigKinds.contains(kind)
      ? !demo && (userSession?.config[kind]?.contains('config.manage') ?? false)
      : canManageRoster;

  /// Whether the person may approve a provider library a Station found: the `plugin.manage`
  /// action, which only the chief holds until a role is given it.
  bool get canManagePlugins => !demo && globalActions.contains('plugin.manage');

  /// The provider libraries [stationId] found on its plugin paths and did not load. Needs
  /// `station.read` on the Station.
  Future<List<FoundLibrary>> loadFoundLibraries(String stationId) async {
    if (demo) return const [];
    final response = await _userRequest(
      'GET',
      '/v1/user/stations/${Uri.encodeComponent(stationId)}/libraries',
    );
    if (response.statusCode != 200) {
      throw StateError('The gateway refused the libraries of $stationId.');
    }
    return (((jsonDecode(response.body) as Map<String, dynamic>)['libraries']
                as List<dynamic>?) ??
            const [])
        .map((item) => FoundLibrary.fromJson(item as Map<String, dynamic>))
        .toList();
  }

  /// Approves [library] for [stationId]: its `plugin` record pins these bytes, or with
  /// [byPublisher] trusts the key that signed them. Without [confirm] the gateway stores nothing
  /// and says what would change; with it the record is stored, as [previewed] (the answer
  /// without it) showed. Throws [RosterRefused] with the
  /// gateway's reason and [RosterChanged] when the record changed meanwhile.
  Future<LibraryApproval> approveLibrary(
    String stationId,
    FoundLibrary library, {
    bool byPublisher = false,
    bool confirm = false,
    LibraryApproval? previewed,
  }) async {
    if (demo) {
      throw StateError('Approving a library is unavailable in preview.');
    }
    final response = await _userRequest(
      'POST',
      '/v1/user/stations/${Uri.encodeComponent(stationId)}/libraries/approve',
      body: {
        'file': library.file,
        'digest': library.digest,
        'trust': byPublisher ? 'publisher' : 'pin',
        'confirm': confirm,
        // What the preview showed, so a confirmation is for exactly that.
        'record_revision': ?previewed?.recordRevision,
        if (byPublisher) 'publisher': ?previewed?.publisher,
      },
    );
    switch (response.statusCode) {
      case 200:
        return LibraryApproval.fromJson(
          jsonDecode(response.body) as Map<String, dynamic>,
        );
      case 422:
        throw RosterRefused(
          (jsonDecode(response.body) as Map<String, dynamic>)['refused']
              as String,
        );
      case 409:
        throw const RosterChanged();
      case 403:
        throw StateError('Approving a library takes the plugin.manage action.');
      default:
        throw StateError('The gateway refused the approval.');
    }
  }

  /// Whether the person may list any record the Roster page shows.
  bool get canReadAnyRecords =>
      canReadRoster || rosterConfigKinds.any((kind) => canReadRecords(kind));

  /// The person's actions on the global access policy and the accounts (`access.read`,
  /// `access.manage`, `account.manage`).
  List<String> get globalActions => userSession?.globalActions ?? const [];

  /// Operations whose own access policy this account may read (`access.read`).
  List<String> get accessOperations => _operationsWith('access.read');

  /// Whether the Access page has anything to show this person: the global policy, the
  /// accounts, or an Operation's own policy.
  bool get canOpenAccess =>
      globalActions.contains('access.read') ||
      globalActions.contains('account.manage') ||
      (userSession?.operations.any(
            (operation) => operation.actions.contains('access.read'),
          ) ??
          false);

  /// Whether the Compartments page has anything to show this person: they manage compartments,
  /// may consent to a cover, or are read into one.
  bool get canOpenCompartments =>
      globalActions.contains('compartment.manage') ||
      (userSession?.operations.any(
            (operation) =>
                operation.actions.contains('compartment.cover') ||
                operation.compartments.isNotEmpty,
          ) ??
          false);

  /// Sends one request of the Access page; a write names the `revision` it read, which the
  /// gateway checks (`If-Match`).
  Future<http.Response> accessRequest(
    String method,
    String path, {
    Object? body,
    String? revision,
  }) => _userRequest(
    method,
    path,
    body: body,
    headers: {if (revision != null) 'if-match': '"$revision"'},
  );

  /// The path of a roster record or kind, with the Station whose own records are meant
  /// (`station`; the global ones when null) and a confirmation of a loosening.
  static String _rosterPath(
    String kind, {
    String? key,
    String? station,
    bool confirm = false,
  }) {
    final query = [
      if (station != null) 'station=${Uri.encodeQueryComponent(station)}',
      if (confirm) 'confirm=true',
    ].join('&');
    return '/v1/user/roster/${Uri.encodeComponent(kind)}'
        '${key == null ? '' : '/${Uri.encodeComponent(key)}'}'
        '${query.isEmpty ? '' : '?$query'}';
  }

  /// The roster records of one kind (`operations`, `agents`, `roles`, `covers` or
  /// `assistant`); with a [station], the records that Station has of its own.
  Future<RosterRecords> loadRoster(String kind, {String? station}) async {
    if (demo) return RosterRecords.demo(kind);
    final response = await _userRequest(
      'GET',
      _rosterPath(kind, station: station),
    );
    if (response.statusCode == 503) {
      throw StateError('Universal Exports serves no roster.');
    }
    if (response.statusCode != 200) {
      throw StateError('The gateway refused the roster.');
    }
    return RosterRecords.fromJson(
      jsonDecode(response.body) as Map<String, dynamic>,
    );
  }

  /// What MCP server [name] gives an Agent: a Station starts it and lists its tools on request.
  /// A refusal or a failure throws [QmRefused] in the gateway's own words.
  Future<McpTools> listMcpTools(String name, {String? station}) async {
    if (demo) return McpToolsDemo.of(name);
    final response = await _userRequest(
      'POST',
      '/v1/user/mcp/${Uri.encodeComponent(name)}/tools',
      body: station == null ? <String, Object?>{} : {'station_id': station},
    );
    if (response.statusCode != 200) {
      String? words;
      try {
        words =
            (jsonDecode(response.body) as Map<String, dynamic>)['error']
                as String?;
      } on Object {
        words = null;
      }
      throw QmRefused(
        words ??
            (response.statusCode == 403
                ? 'This account may not list the tools of $name.'
                : 'The gateway could not list the tools of $name '
                      '(HTTP ${response.statusCode}).'),
      );
    }
    return McpTools.fromJson(jsonDecode(response.body) as Map<String, dynamic>);
  }

  /// The overlays each Station fetched, as it reported them at check-in.
  Future<List<OverlayStore>> loadOverlayStores() async {
    if (demo) return demoOverlayStores;
    final response = await _userRequest('GET', '/v1/user/overlays');
    if (response.statusCode != 200) {
      throw _readRefused(response.statusCode, 'the fetched overlays');
    }
    final answer = jsonDecode(response.body) as Map<String, dynamic>;
    return [
      for (final store in (answer['stations'] as List<dynamic>?) ?? const [])
        OverlayStore.fromJson(store as Map<String, dynamic>),
    ];
  }

  /// How records of one kind are shown, from the type that declares them; read once.
  Future<RecordFormSpec> loadRecordForm(String kind, {String? path}) async {
    final cacheKey = path ?? kind;
    final known = _recordForms[cacheKey];
    if (known != null) return known;
    final Map<String, dynamic> answer;
    if (demo) {
      answer =
          (jsonDecode(await rootBundle.loadString('assets/record_forms.json'))
                  as Map<String, dynamic>)[kind]
              as Map<String, dynamic>;
    } else {
      final response = await _userRequest(
        'GET',
        path ?? '/v1/user/roster/${Uri.encodeComponent(kind)}/schema',
      );
      if (response.statusCode != 200) {
        throw StateError('The gateway refused the form of these records.');
      }
      answer = jsonDecode(response.body) as Map<String, dynamic>;
    }
    return _recordForms[cacheKey] = RecordFormSpec.fromJson(answer);
  }

  final _recordForms = <String, RecordFormSpec>{};

  /// Every provider the Stations and the gateway report, with the schema and form of each one's
  /// configuration. A person who may read no host's providers gets an empty report, and a form
  /// then lets provider choices be typed.
  Future<ProvidersReport> loadProviders() async {
    if (demo) return const ProvidersReport();
    try {
      final response = await _userRequest('GET', '/v1/user/providers');
      if (response.statusCode != 200) return const ProvidersReport();
      return ProvidersReport.fromJson(
        jsonDecode(response.body) as Map<String, dynamic>,
      );
    } on Object {
      return const ProvidersReport();
    }
  }

  /// One Operation as its Stations resolve it: its definition with its ancestors' keys and
  /// the Operation that wrote each. Needs `roster.read`.
  Future<EffectiveOperationSummary> effectiveOperation(
    String operationId,
  ) async {
    if (demo) {
      throw StateError('The effective policy is unavailable in preview.');
    }
    final response = await _userRequest(
      'GET',
      '/v1/user/roster/operation/${Uri.encodeComponent(operationId)}/effective',
    );
    if (response.statusCode != 200) {
      throw StateError('The gateway refused the effective policy.');
    }
    return EffectiveOperationSummary.fromJson(
      jsonDecode(response.body) as Map<String, dynamic>,
    );
  }

  /// Stores one record's definition; returns the roster revision it moved to and what the
  /// stored record weakens. Throws [RosterRefused] with the reason when the roster it would
  /// leave is not acceptable, and [RosterChanged] when `revision`, the one the record was read
  /// at (`0`: there was none), is no longer its own.
  Future<RosterChange> saveRosterRecord(
    String kind,
    String key,
    Map<String, dynamic> definition, {
    String? revision,
    bool confirm = false,
    String? station,
  }) async {
    if (demo) throw StateError('Roster changes are unavailable in preview.');
    return _rosterChange(
      await _userRequest(
        'PUT',
        _rosterPath(kind, key: key, station: station, confirm: confirm),
        body: definition,
        headers: {if (revision != null) 'if-match': '"$revision"'},
      ),
    );
  }

  /// Removes one record; returns the roster revision it moved to.
  Future<RosterChange> deleteRosterRecord(
    String kind,
    String key, {
    String? revision,
    String? station,
  }) async {
    if (demo) throw StateError('Roster changes are unavailable in preview.');
    return _rosterChange(
      await _userRequest(
        'DELETE',
        _rosterPath(kind, key: key, station: station),
        headers: {if (revision != null) 'if-match': '"$revision"'},
      ),
    );
  }

  RosterChange _rosterChange(http.Response response) {
    switch (response.statusCode) {
      case 200:
        final answer = jsonDecode(response.body) as Map<String, dynamic>;
        // A trust-root family holds back what loosens what is in force until it is sent again
        // with the confirmation.
        if (answer['applied'] == false) {
          throw RosterHeld(
            ((answer['weakened'] as List<dynamic>?) ?? const []).cast<String>(),
          );
        }
        return RosterChange.fromJson(answer);
      case 422:
        throw RosterRefused(
          (jsonDecode(response.body) as Map<String, dynamic>)['refused']
              as String,
        );
      case 409:
        final answer = jsonDecode(response.body.isEmpty ? '{}' : response.body);
        if (answer is Map && answer.containsKey('changed')) {
          throw const RosterChanged();
        }
        throw StateError('This roster is read-only; edit its files instead.');
      case 404:
        throw StateError('There is no such roster record.');
      default:
        throw StateError('The gateway refused the roster change.');
    }
  }

  /// Writes a memory, tradecraft, rule or contact: a new one of [kind] in [scope], or, with
  /// [id], its next revision from [revision], which is refused once it has moved on.
  /// [compartments], when given, protect it; [topics] are kept as they were when null. Answers
  /// the Report as it is now: `standing`, or `open` where the person may only propose.
  Future<ReportSummary> saveKnowledge({
    required String title,
    required String text,
    String? scope,
    String kind = 'memory',
    String summary = '',
    String? id,
    int? revision,
    List<String>? topics,
    List<String>? compartments,
  }) async {
    if (demo) throw StateError('Changes are unavailable in preview.');
    final body = {
      if (id == null) 'scope': scope,
      if (id == null) 'kind': kind,
      'title': title,
      if (summary.isNotEmpty) 'summary': summary,
      'text': text,
      'revision': ?revision,
      'topics': ?topics,
      'compartments': ?compartments,
    };
    return ReportSummary.fromJson(
      await _reportsCall(
        id == null ? 'POST' : 'PUT',
        id == null ? '/v1/reports' : '/v1/reports/${Uri.encodeComponent(id)}',
        'the change',
        body: body,
      ),
    );
  }

  /// Forgets a memory with its earlier revisions, or retires tradecraft, a rule or a contact;
  /// where the person may only propose it, it waits for a verdict.
  Future<void> forgetKnowledge(String id) async {
    if (demo) throw StateError('Changes are unavailable in preview.');
    await _reportsCall(
      'DELETE',
      '/v1/reports/${Uri.encodeComponent(id)}',
      'forgetting it',
    );
  }

  /// Accepts what an Agent proposed for knowledge, or closes it with no action.
  Future<void> decideKnowledge(String id, {required bool approve}) async {
    if (demo) throw StateError('Changes are unavailable in preview.');
    await assessReport(id, {
      'assessment': approve ? 'accepted' : 'no_action',
      'reason': approve
          ? 'Accepted in Outer Office.'
          : 'Declined in Outer Office.',
    });
  }

  /// The Report [id] as the Markdown document the gateway writes: its fields as front matter,
  /// its text as the body.
  Future<String> loadReportMarkdown(String id) async {
    if (demo) {
      final report = _demoReports.reports.firstWhere(
        (report) => report.id == id,
        orElse: () => throw const GatewayRefused(404, 'No such report.'),
      );
      return '---\nid: ${jsonEncode(report.id)}\nkind: ${jsonEncode(report.kind)}\n'
          'title: ${jsonEncode(report.title)}\n---\n\n${report.text ?? ''}';
    }
    return (await loadDocument(
      '/v1/reports/${Uri.encodeComponent(id)}/document',
    )).markdown;
  }

  /// Why a read of [what] came back with [status]: the person may not, or it failed.
  StateError _readRefused(int status, String what) => status == 403
      ? ReadForbidden('This account may not read $what.')
      : StateError(
          'Universal Exports could not give $what (HTTP $status). Try again.',
        );

  /// The pool accounts an Operation may draw from.
  Future<List<PoolAccountSummary>> loadPools(String operationId) async {
    if (demo) {
      return const [
        PoolAccountSummary(
          pool: 'claude-team',
          account: 'alpha',
          handler: 'claude',
          kind: 'claude-oauth-token',
          active: ['mission-007'],
          maxConcurrent: 2,
          windows: [
            QuotaWindowSummary(name: 'five_hour', usedPermille: 640),
            QuotaWindowSummary(name: 'seven_day', usedPermille: 210),
          ],
          tokensToday: 182_400,
          login: PoolLogin(
            stations: ['station-a', 'station-b'],
            expiresAt: 1_798_172_800,
            renewedAt: 1_797_990_000,
            lastResult: 'renewed',
            lastAttemptAt: 1_797_990_000,
          ),
        ),
        PoolAccountSummary(
          pool: 'claude-team',
          account: 'beta',
          handler: 'claude',
          kind: 'claude-oauth-token',
          active: [],
          windows: [
            QuotaWindowSummary(
              name: 'five_hour',
              usedPermille: 1000,
              status: 'rejected',
            ),
          ],
          limitedUntil: 1_798_003_600,
          tokensToday: 951_020,
          login: PoolLogin(
            needsPerson: 'the login was refused as expired',
            needsPersonCommand: 'ai6 pools add-login claude-team beta --handler claude --replace',
            lastResult: 'failed: refused as expired',
            failures: 3,
          ),
        ),
      ];
    }
    final token = accessToken;
    if (token == null) {
      throw StateError('Sign in before viewing account pools.');
    }
    final response = await _client.get(
      apiOrigin.resolve(
        '/v1/user/operations/${Uri.encodeComponent(operationId)}/pools',
      ),
      headers: {'authorization': 'Bearer $token'},
    );
    if (response.statusCode != 200) {
      throw _readRefused(response.statusCode, 'the account pools');
    }
    final board = jsonDecode(response.body) as Map<String, dynamic>;
    return [
      for (final account in board['accounts'] as List<dynamic>)
        PoolAccountSummary.fromJson(account as Map<String, dynamic>),
    ];
  }

  /// The pool accounts Moneypenny's routes draw from, which no Operation does (`config.read`
  /// on her own configuration); a refusal is a [ReadForbidden].
  Future<List<PoolAccountSummary>> loadAssistantPools() async {
    if (demo) {
      return const [
        PoolAccountSummary(
          pool: 'grok-free',
          account: 'free',
          handler: 'acp',
          kind: 'harness-login',
          active: [],
          windows: [QuotaWindowSummary(name: 'tokens', usedPermille: 910)],
          limitedUntil: 1_798_003_600,
          tokensToday: 540_000,
        ),
      ];
    }
    final response = await _userRequest('GET', '/v1/user/assistant/pools');
    if (response.statusCode != 200) {
      throw _readRefused(response.statusCode, 'her account pools');
    }
    final board = jsonDecode(response.body) as Map<String, dynamic>;
    return [
      for (final account in board['accounts'] as List<dynamic>)
        PoolAccountSummary.fromJson(account as Map<String, dynamic>),
    ];
  }

  /// Operations whose Agents and records this account may read (`agent.read`).
  List<String> get agentOperations => _operationsWith('agent.read');

  static const _demoAgents = [
    AgentSummary(
      agent: '007',
      posted: true,
      operation: AgentTallySummary(done: 12, failed: 1, stalled: 1),
      routes: [AgentRouteSummary(handler: 'claude', model: 'sonnet')],
      clearance: 'field',
      configuredClearance: 'desk',
      grant: ClearanceGrantSummary(
        clearance: 'field',
        signer: 'operator',
        approval: 'green-ink-preview',
      ),
      retirement: RetirementSummary(
        retireOn: '2027-01-31',
        onRetire: 'desk',
        status: 'retiring',
      ),
    ),
    AgentSummary(
      agent: '008',
      posted: true,
      operation: AgentTallySummary(done: 4),
      routes: [AgentRouteSummary(handler: 'codex', model: 'gpt-5.6')],
      clearance: 'field',
      configuredClearance: 'field',
    ),
  ];

  /// The Agents of an Operation and their records there.
  Future<List<AgentSummary>> loadAgents(String operationId) async {
    if (demo) return _demoAgents;
    final epoch = _searchEpoch;
    final response = await _userRequest(
      'GET',
      '/v1/user/operations/${Uri.encodeComponent(operationId)}/agents',
    );
    if (response.statusCode != 200) {
      if (epoch == _searchEpoch && response.statusCode == 403) {
        _loadedAgents.remove(operationId);
      }
      throw _readRefused(response.statusCode, 'the Operation\'s Agents');
    }
    final agents = [
      for (final agent in jsonDecode(response.body) as List<dynamic>)
        AgentSummary.fromJson(agent as Map<String, dynamic>),
    ];
    if (epoch == _searchEpoch) {
      _loadedAgents[operationId] = List.unmodifiable(agents);
    }
    return agents;
  }

  /// The models each account and route may use, as the Stations found them (`roster.read`).
  Future<List<DiscoveredModels>> loadModels() async {
    if (demo) {
      return const [
        DiscoveredModels(
          station: 'preview',
          source: 'team/alpha',
          handler: 'claude',
          options: StartOptionsReport(
            models: StartAnswer.known([
              DiscoveredModel(id: 'opus', efforts: ['low', 'high']),
              DiscoveredModel(id: 'haiku'),
            ]),
            efforts: StartAnswer.known([
              DiscoveredChoice(id: 'low'),
              DiscoveredChoice(id: 'high'),
            ]),
            modes: StartAnswer.known([
              DiscoveredChoice(id: 'manual'),
              DiscoveredChoice(id: 'plan'),
            ]),
            config: StartAnswer.notSupported(),
            sessions: StartAnswer.notSupported(),
          ),
        ),
      ];
    }
    final response = await _userRequest('GET', '/v1/user/models');
    if (response.statusCode != 200) {
      throw _readRefused(response.statusCode, 'the models');
    }
    return [
      for (final found in jsonDecode(response.body) as List<dynamic>)
        DiscoveredModels.fromJson(found as Map<String, dynamic>),
    ];
  }

  /// Whether this account may read an Operation's scorecard: `agent.read` there and
  /// `roster.read`, since it shows which model each Agent ran on.
  bool canReadScorecard(String operationId) =>
      canReadRoster && agentOperations.contains(operationId);

  /// How each Agent, route and model has run an Operation's Missions over its window.
  Future<ScorecardSummary> loadScorecard(String operationId) async {
    if (demo) {
      return ScorecardSummary.fromJson({
        'window_days': 30,
        'small_sample': 5,
        'agents': [
          {
            'agent': '007',
            'standing': {
              'judged': 13,
              'failure_rate': 0.15,
              'small_sample': false,
              'history': {
                'done': [
                  {'mission_id': 'mission-007', 'run_id': 'mission-007.1'},
                ],
              },
              'usage': {'input': 1200, 'output': 300, 'cost_micro_usd': 40000},
              'wall_secs': 1800,
            },
            'routes': [],
          },
        ],
        'models': [],
      });
    }
    final response = await _userRequest(
      'GET',
      '/v1/user/operations/${Uri.encodeComponent(operationId)}/agents/scorecard',
    );
    if (response.statusCode != 200) {
      throw _readRefused(response.statusCode, "the Operation's scorecard");
    }
    return ScorecardSummary.fromJson(
      jsonDecode(response.body) as Map<String, dynamic>,
    );
  }

  /// Holds an Agent at `clearance` or below in an Operation (`agent.configure`).
  Future<void> lowerClearance(
    String operationId,
    String agent,
    String clearance,
    String reason,
  ) async {
    if (demo) throw StateError('Clearance changes are unavailable in preview.');
    final response = await _userRequest(
      'PUT',
      '/v1/user/operations/${Uri.encodeComponent(operationId)}/agents/${Uri.encodeComponent(agent)}/clearance',
      body: {'clearance': clearance, 'reason': reason},
    );
    if (response.statusCode != 200) {
      throw StateError('The gateway refused to lower the clearance.');
    }
  }

  /// Lifts a hold on an Agent, or on the route it names (`agent.configure`).
  Future<void> liftHold(
    String operationId,
    String agent,
    HoldSummary hold,
  ) async {
    if (demo) throw StateError('Holds are unavailable in preview.');
    final query = hold.wholeAgent
        ? ''
        : '?${Uri(queryParameters: {'handler': hold.handler!, 'model': ?hold.model, 'pool': ?hold.pool}).query}';
    final response = await _userRequest(
      'DELETE',
      '/v1/user/operations/${Uri.encodeComponent(operationId)}/agents/${Uri.encodeComponent(agent)}/hold$query',
    );
    if (response.statusCode != 200) {
      throw StateError('The gateway refused to lift the hold.');
    }
  }

  /// Removes an Agent's clearance grant in an Operation (`agent.configure`).
  Future<void> revokeClearanceGrant(String operationId, String agent) async {
    if (demo) throw StateError('Clearance changes are unavailable in preview.');
    final response = await _userRequest(
      'DELETE',
      '/v1/user/operations/${Uri.encodeComponent(operationId)}/agents/${Uri.encodeComponent(agent)}/clearance',
    );
    if (response.statusCode != 200) {
      throw StateError('The gateway refused to remove the clearance grant.');
    }
  }

  List<String> _operationsWith(String action) {
    if (demo) return const ['G'];
    return (userSession?.operations
              .where((operation) => operation.actions.contains(action))
              .map((operation) => operation.operationId)
              .toList() ??
          <String>[])
      ..sort();
  }

  /// Operations whose green ink requests this account may decide (`approval.decide`).
  List<String> get greenInkOperations => _operationsWith('approval.decide');

  /// Operations whose `ask_person` questions this account may read and answer (`mission.read`).
  List<String> get greenInkQuestionOperations =>
      _operationsWith('mission.read');

  /// Operations whose green ink inbox this account may open (step approvals or questions).
  List<String> get greenInkInboxOperations =>
      ({...greenInkOperations, ...greenInkQuestionOperations}.toList()..sort());

  /// Whether this account may approve, reject, rework, or talk over step requests in [operationId].
  bool canDecideGreenInk(String operationId) =>
      demo || greenInkOperations.contains(operationId);

  /// Whether this account may answer `ask_person` questions in [operationId].
  bool canAnswerGreenInkQuestions(String operationId) =>
      demo || greenInkQuestionOperations.contains(operationId);

  /// Operations whose class authorisations this account manages (`approval.class`).
  List<String> get classAuthorizationOperations =>
      _operationsWith('approval.class');

  Future<http.Response> _userRequest(
    String method,
    String path, {
    Object? body,
    Map<String, String>? headers,
  }) async {
    final token = accessToken;
    if (token == null) throw StateError('Sign in first.');
    final request = http.Request(method, apiOrigin.resolve(path))
      ..headers['authorization'] = 'Bearer $token';
    if (headers != null) request.headers.addAll(headers);
    if (body != null) {
      request.headers['content-type'] = 'application/json';
      request.body = jsonEncode(body);
    }
    return http.Response.fromStream(await _client.send(request));
  }

  /// Registered suites and their budgets for the trial queue dialog.
  Future<List<Map<String, dynamic>>> loadTrialSuites(String operationId) async {
    if (demo) return const [];
    final response = await _userRequest(
      'GET',
      '/v1/user/operations/${Uri.encodeComponent(operationId)}/trial-suites',
    );
    if (response.statusCode != 200) {
      throw StateError('Could not read trial suites (${response.statusCode}).');
    }
    return (jsonDecode(response.body) as List<dynamic>)
        .cast<Map<String, dynamic>>();
  }

  /// Queues a case once the operator has seen and confirmed its budget.
  Future<String> queueSuiteTrial(
    String operationId,
    String agent,
    AgentRouteSummary route,
    String suite,
    String caseId,
  ) async {
    final response = await _userRequest(
      'POST',
      '/v1/user/operations/${Uri.encodeComponent(operationId)}/trials',
      body: {
        'agent': agent,
        'route': {
          'handler': route.handler,
          'model': route.model,
          if (route.pool != null) 'pool': route.pool,
        },
        'work': {'kind': 'suite', 'suite': suite, 'case': caseId},
      },
    );
    if (response.statusCode != 202) {
      throw StateError('Could not queue the trial (${response.statusCode}).');
    }
    final result = jsonDecode(response.body) as Map<String, dynamic>;
    return (result['handle'] ?? result['mission_id']) as String;
  }

  /// The steps waiting for green ink in an Operation, oldest first.
  static List<GreenInkRequestSummary> _demoGreenInk(String operationId) => [
    GreenInkRequestSummary(
      id: 'green-ink-preview',
      operationId: operationId,
      missionId: 'mission-007',
      runId: 'preview-run-007',
      agent: '007',
      kind: 'push',
      target: 'origin:refs/heads/main',
      reason:
          '## Why this push\n\nThe release branch passed review; push it to main. '
          'Tracked as OPS-12 and acme/demo#12, continuing mission-007.',
      links: const [
        GreenInkLink(label: 'PR 42', url: 'https://github.com/o/n/pull/42'),
      ],
      requestedAt: _demoNow() - 420,
      expiresAt: _demoNow() + 82_800,
    ),
  ];

  Future<List<GreenInkRequestSummary>> loadGreenInk(String operationId) async {
    if (demo) return _demoGreenInk(operationId);
    final path = canDecideGreenInk(operationId)
        ? '/v1/user/operations/${Uri.encodeComponent(operationId)}/green-ink'
        : canAnswerGreenInkQuestions(operationId)
        ? '/v1/user/operations/${Uri.encodeComponent(operationId)}/green-ink/questions'
        : throw StateError(
            'Your account lacks approval.decide or mission.read in this Operation.',
          );
    final response = await _userRequest('GET', path);
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        'The gateway refused the green ink inbox.',
      );
    }
    return [
      for (final request in jsonDecode(response.body) as List<dynamic>)
        GreenInkRequestSummary.fromJson(request as Map<String, dynamic>),
    ];
  }

  /// Where an Operation's Sources are read on the web, to link what a reason names, read once
  /// each sign-in. Not knowing costs only the links.
  Future<List<SourcePageSummary>> loadSourcePages(String operationId) =>
      _sourcePages[operationId] ??= _readSourcePages(operationId);

  final _sourcePages = <String, Future<List<SourcePageSummary>>>{};

  Future<List<SourcePageSummary>> _readSourcePages(String operationId) async {
    if (demo) {
      return const [
        SourcePageSummary(provider: 'github', web: 'https://github.com/o/n'),
      ];
    }
    try {
      final response = await _userRequest(
        'GET',
        '/v1/user/operations/${Uri.encodeComponent(operationId)}'
            '/green-ink/sources',
      );
      if (response.statusCode != 200) return const [];
      return [
        for (final page in jsonDecode(response.body) as List<dynamic>)
          SourcePageSummary.fromJson(page as Map<String, dynamic>),
      ];
    } on Object {
      return const [];
    }
  }

  /// The requests of an Operation that expired with no decision, the newest first.
  Future<List<ExpiredGreenInkSummary>> loadExpiredGreenInk(
    String operationId,
  ) async {
    if (demo) {
      return [
        ExpiredGreenInkSummary(
          request: _demoGreenInk(operationId).single,
          expiredAt: _demoNow() - 3_600,
        ),
      ];
    }
    final response = await _userRequest(
      'GET',
      '/v1/user/operations/${Uri.encodeComponent(operationId)}/green-ink/expired',
    );
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        'The gateway refused the expired green ink.',
      );
    }
    return [
      for (final record in jsonDecode(response.body) as List<dynamic>)
        ExpiredGreenInkSummary.fromJson(record as Map<String, dynamic>),
    ];
  }

  /// The requests of an Operation a person rejected, the newest first.
  Future<List<ExpiredGreenInkSummary>> loadRejectedGreenInk(
    String operationId,
  ) async {
    if (demo) {
      return const [];
    }
    final response = await _userRequest(
      'GET',
      '/v1/user/operations/${Uri.encodeComponent(operationId)}/green-ink/rejected',
    );
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        'The gateway refused the rejected green ink.',
      );
    }
    return [
      for (final record in jsonDecode(response.body) as List<dynamic>)
        ExpiredGreenInkSummary.fromJson(record as Map<String, dynamic>),
    ];
  }

  Future<http.Response> _postGreenInk(
    String operationId,
    String requestId,
    String verb,
    Map<String, Object?> body, {
    String permission = 'approval.decide',
    required String conflictMessage,
    required String fallbackMessage,
  }) async {
    if (demo) {
      throw StateError('Green ink decisions are unavailable in preview.');
    }
    final response = await _userRequest(
      'POST',
      '/v1/user/operations/${Uri.encodeComponent(operationId)}'
          '/green-ink/${Uri.encodeComponent(requestId)}/$verb',
      body: body,
    );
    switch (response.statusCode) {
      case 200:
        return response;
      case 400:
        final decoded = jsonDecode(response.body);
        final detail = decoded is Map ? decoded['error'] as String? : null;
        throw StateError(detail ?? fallbackMessage);
      case 403:
        throw StateError('Your account lacks $permission in this Operation.');
      case 404 || 409:
        final decoded = response.body.isNotEmpty
            ? jsonDecode(response.body)
            : null;
        final detail = decoded is Map ? decoded['error'] as String? : null;
        throw StateError(detail ?? conflictMessage);
      default:
        throw StateError(fallbackMessage);
    }
  }

  /// Opens a request that expired undecided or was rejected again: it waits for a decision, and its Mission with
  /// it.
  Future<void> rearmGreenInk({
    required String operationId,
    required String requestId,
    String? note,
  }) async {
    await _postGreenInk(
      operationId,
      requestId,
      'rearm',
      {'note': ?note},
      conflictMessage: 'The request is no longer an expired or rejected one.',
      fallbackMessage: 'The gateway refused to re-arm the request.',
    );
    await refresh();
  }

  /// Signs or refuses one request; an approval lasts `expiresInSecs` (one hour when null).
  Future<void> decideGreenInk({
    required String operationId,
    required String requestId,
    required bool approve,
    int? expiresInSecs,
    String? note,
    String? option,
    Map<String, Object?>? answers,
  }) async {
    await _postGreenInk(
      operationId,
      requestId,
      approve ? 'approve' : 'reject',
      approve
          ? {
              'expires_in_secs': ?expiresInSecs,
              'note': ?note,
              'option': ?option,
              'answers': ?answers,
            }
          : {'reason': ?note},
      conflictMessage: 'The request was already decided or has expired.',
      fallbackMessage: 'The gateway refused the green ink decision.',
    );
    await refresh();
  }

  /// Sends a waiting request back to its Agent to revise and ask again.
  Future<GreenInkRequestSummary> reworkGreenInk({
    required String operationId,
    required String requestId,
    required String note,
  }) async {
    final response = await _postGreenInk(
      operationId,
      requestId,
      'rework',
      {'note': note},
      conflictMessage: 'The request cannot be sent back right now.',
      fallbackMessage: 'The gateway refused to send the request back.',
    );
    final updated = GreenInkRequestSummary.fromJson(
      jsonDecode(response.body) as Map<String, dynamic>,
    );
    await refresh();
    return updated;
  }

  /// Sends a message to the Agent on a waiting request without deciding it.
  Future<GreenInkRequestSummary> sayGreenInk({
    required String operationId,
    required String requestId,
    required String text,
  }) async {
    final response = await _postGreenInk(
      operationId,
      requestId,
      'say',
      {'text': text},
      conflictMessage: 'The request cannot take a message right now.',
      fallbackMessage: 'The gateway refused the message on the request.',
    );
    final updated = GreenInkRequestSummary.fromJson(
      jsonDecode(response.body) as Map<String, dynamic>,
    );
    await refresh();
    return updated;
  }

  /// Submits typed form answers to an `ask_person` question or a green-ink request with a form.
  Future<void> answerGreenInk({
    required String operationId,
    required String requestId,
    required Map<String, Object?> answers,
    int? expiresInSecs,
    String? note,
    String? option,
  }) async {
    await _postGreenInk(
      operationId,
      requestId,
      'answer',
      {
        'answers': answers,
        'expires_in_secs': ?expiresInSecs,
        'note': ?note,
        'option': ?option,
      },
      permission: 'mission.read',
      conflictMessage:
          'The question or request was already decided or has expired.',
      fallbackMessage: 'The gateway refused the answers.',
    );
    await refresh();
  }

  /// An Operation's class authorisations, oldest first.
  Future<List<ClassAuthorizationSummary>> loadClassAuthorizations(
    String operationId,
  ) async {
    if (demo) {
      return [
        ClassAuthorizationSummary(
          id: 'class-preview',
          kinds: const ['push'],
          targetPattern: 'origin:refs/heads/ai6/*',
          agents: const ['007'],
          roles: const [],
          clearanceMin: 'field',
          maxUses: 10,
          uses: 3,
          expiresAt: _demoNow() + 82_800,
          signer: 'operator-007',
        ),
      ];
    }
    final response = await _userRequest(
      'GET',
      '/v1/user/operations/${Uri.encodeComponent(operationId)}/class-authorizations',
    );
    if (response.statusCode != 200) {
      throw StateError('The gateway refused class authorisations.');
    }
    return [
      for (final record in jsonDecode(response.body) as List<dynamic>)
        ClassAuthorizationSummary.fromJson(record as Map<String, dynamic>),
    ];
  }

  Future<void> revokeClassAuthorization({
    required String operationId,
    required String id,
  }) async {
    if (demo) throw StateError('Revoking is unavailable in preview.');
    final response = await _userRequest(
      'DELETE',
      '/v1/user/operations/${Uri.encodeComponent(operationId)}'
          '/class-authorizations/${Uri.encodeComponent(id)}',
    );
    if (response.statusCode != 200) {
      throw StateError(
        'The gateway refused to revoke the class authorisation.',
      );
    }
  }

  bool get canReadAudit =>
      (userSession?.operations.any(
            (operation) => operation.actions.contains('audit.read'),
          ) ??
          false) ||
      (userSession?.stations.any(
            (station) => station.actions.contains('audit.read'),
          ) ??
          false);

  List<String> get readableStations =>
      userSession?.stations
          .where((station) => station.actions.contains('station.read'))
          .map((station) => station.stationId)
          .toList(growable: false) ??
      const [];

  /// Whether this account may read [station]'s settings, which the Stations page links to.
  bool readsSettings(StationSummary station) =>
      !demo && readableStations.contains(station.stationId);

  bool canConfigureStation(String stationId) =>
      userSession?.stations.any(
        (station) =>
            station.stationId == stationId &&
            station.actions.contains('station.configure'),
      ) ??
      false;

  bool canEnrollStation(String stationId) =>
      userSession?.stations.any(
        (station) =>
            station.stationId == stationId &&
            station.actions.contains('station.enroll'),
      ) ??
      false;

  Uri _pairingUri(String tail, String stationId) {
    final base = apiOrigin.resolve('/v1/user/stations/pairing$tail');
    return base.replace(
      queryParameters: {...base.queryParameters, 'station': stationId},
    );
  }

  String _pairingErrorMessage(http.Response response, String fallback) {
    try {
      final decoded = jsonDecode(response.body);
      if (decoded is Map<String, dynamic> && decoded['error'] is String) {
        return decoded['error'] as String;
      }
    } catch (_) {}
    return '$fallback (HTTP ${response.statusCode}).';
  }

  Future<StationPairingStatus> loadStationPairing(String stationId) async {
    if (demo) {
      return StationPairingStatus(
        stationId: stationId,
        listening: true,
        peerId: 'sha256:demo000000000000000000000000000000000000000000000000000000000000',
        listen: '127.0.0.1:7443',
        options: const StationPairingOptions(
          invitation: true,
          device: true,
          pin: false,
          pinAttempts: 1,
        ),
      );
    }
    final token = accessToken;
    if (token == null) {
      throw StateError('Sign in before viewing Station pairing.');
    }
    final response = await _client.get(
      _pairingUri('', stationId),
      headers: {'authorization': 'Bearer $token'},
    );
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        _pairingErrorMessage(response, 'The gateway refused pairing status.'),
      );
    }
    return StationPairingStatus.fromJson(
      jsonDecode(response.body) as Map<String, dynamic>,
    );
  }

  Future<StationPairingInvitation> createPairingInvitation(
    String stationId, {
    int uses = 1,
    String validFor = '1h',
    String? label,
  }) async {
    if (demo) {
      return StationPairingInvitation(
        stationId: stationId,
        id: 'demo-inv',
        link: 'ai6-join:sha256:demo/SECRET@127.0.0.1:7443',
        uses: uses,
        validFor: validFor,
        expires: _demoNow() + 3600,
      );
    }
    final token = accessToken;
    if (token == null) {
      throw StateError('Sign in before minting an invitation.');
    }
    final response = await _client.post(
      _pairingUri('/invite', stationId),
      headers: {
        'authorization': 'Bearer $token',
        'content-type': 'application/json',
      },
      body: jsonEncode({
        'station_id': stationId,
        'uses': uses,
        'valid_for': validFor,
        if (label != null && label.isNotEmpty) 'label': label,
      }),
    );
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        _pairingErrorMessage(response, 'The gateway refused the invitation.'),
      );
    }
    return StationPairingInvitation.fromJson(
      jsonDecode(response.body) as Map<String, dynamic>,
    );
  }

  Future<StationPairingPin> showPairingPin(String stationId) async {
    if (demo) {
      throw StateError('PIN pairing is disabled in preview.');
    }
    final token = accessToken;
    if (token == null) {
      throw StateError('Sign in before showing a pairing PIN.');
    }
    final response = await _client.post(
      _pairingUri('/pin', stationId),
      headers: {'authorization': 'Bearer $token'},
    );
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        _pairingErrorMessage(response, 'Could not show a pairing PIN.'),
      );
    }
    return StationPairingPin.fromJson(
      jsonDecode(response.body) as Map<String, dynamic>,
    );
  }

  Future<void> clearPairingPin(String stationId) async {
    if (demo) return;
    final token = accessToken;
    if (token == null) {
      throw StateError('Sign in before withdrawing a pairing PIN.');
    }
    final response = await _client.delete(
      _pairingUri('/pin', stationId),
      headers: {'authorization': 'Bearer $token'},
    );
    if (response.statusCode != 204 && response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        _pairingErrorMessage(response, 'Could not withdraw the pairing PIN.'),
      );
    }
  }

  Future<void> submitPairingPin(
    String stationId,
    String pin, {
    int? slot,
  }) async {
    if (demo) {
      throw StateError('PIN pairing is disabled in preview.');
    }
    final token = accessToken;
    if (token == null) {
      throw StateError('Sign in before submitting a pairing PIN.');
    }
    final response = await _client.post(
      _pairingUri('/submit', stationId),
      headers: {
        'authorization': 'Bearer $token',
        'content-type': 'application/json',
      },
      body: jsonEncode({'station_id': stationId, 'slot': ?slot, 'pin': pin}),
    );
    if (response.statusCode < 200 || response.statusCode >= 300) {
      throw GatewayRefused(
        response.statusCode,
        _pairingErrorMessage(response, 'The pairing PIN was refused.'),
      );
    }
  }

  Future<StationPairingDevice> inspectPairingDevice(
    String stationId,
    String code,
  ) async {
    if (demo) {
      return StationPairingDevice(
        stationId: stationId,
        id: 'sha256:demo-joiner',
        source: '10.0.0.5:51234',
        label: 'demo worker',
        expires: _demoNow() + 300,
      );
    }
    final token = accessToken;
    if (token == null) {
      throw StateError('Sign in before inspecting a pending Station.');
    }
    final response = await _client.post(
      _pairingUri('/devices/inspect', stationId),
      headers: {
        'authorization': 'Bearer $token',
        'content-type': 'application/json',
      },
      body: jsonEncode({'code': code}),
    );
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        _pairingErrorMessage(response, 'No waiting Station matches that code.'),
      );
    }
    return StationPairingDevice.fromJson(
      jsonDecode(response.body) as Map<String, dynamic>,
    );
  }

  Future<StationPairingDevice> decidePairingDevice(
    String stationId,
    String code, {
    required bool approve,
    String? expectedPeerId,
  }) async {
    if (approve && (expectedPeerId == null || expectedPeerId.isEmpty)) {
      throw StateError('Inspect the device code before approving it.');
    }
    if (demo) {
      return StationPairingDevice(
        stationId: stationId,
        id: expectedPeerId ?? 'sha256:demo-joiner',
        source: '10.0.0.5:51234',
        label: 'demo worker',
        expires: _demoNow() + 300,
      );
    }
    final token = accessToken;
    if (token == null) {
      throw StateError('Sign in before deciding a pending Station.');
    }
    final verb = approve ? 'approve' : 'deny';
    final response = await _client.post(
      _pairingUri('/devices/$verb', stationId),
      headers: {
        'authorization': 'Bearer $token',
        'content-type': 'application/json',
      },
      body: jsonEncode({
        'code': code,
        if (approve) 'expected_peer_id': expectedPeerId,
      }),
    );
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        _pairingErrorMessage(
          response,
          'Could not ${approve ? 'approve' : 'deny'} that Station.',
        ),
      );
    }
    return StationPairingDevice.fromJson(
      jsonDecode(response.body) as Map<String, dynamic>,
    );
  }

  Future<StationSettingsSummary> loadStationSettings(String stationId) async {
    if (demo) {
      return StationSettingsSummary(
        stationId: stationId,
        maxConcurrentMissions: 4,
        configured: false,
        executionEnabled: true,
      );
    }
    final token = accessToken;
    if (token == null) {
      throw StateError('Sign in before viewing Station settings.');
    }
    final response = await _client.get(
      apiOrigin.resolve('/v1/user/stations/$stationId/settings'),
      headers: {'authorization': 'Bearer $token'},
    );
    if (response.statusCode != 200) {
      throw StateError('The gateway refused Station settings.');
    }
    return StationSettingsSummary.fromJson(
      jsonDecode(response.body) as Map<String, dynamic>,
    );
  }

  /// Sets a Station's Mission capacity and, when given, the free memory (MiB) and CPU
  /// percent past which it takes no new Missions; a limit left out keeps its value.
  Future<void> saveStationSettings(
    String stationId,
    int maxConcurrentMissions, {
    int? minFreeMemoryMb,
    int? maxCpuPercent,
  }) async {
    if (demo) {
      throw StateError('Station settings are unavailable in preview.');
    }
    final token = accessToken;
    if (token == null) {
      throw StateError('Sign in before changing Station settings.');
    }
    final response = await _client.put(
      apiOrigin.resolve('/v1/user/stations/$stationId/settings'),
      headers: {
        'authorization': 'Bearer $token',
        'content-type': 'application/json',
      },
      body: jsonEncode({
        'max_concurrent_missions': maxConcurrentMissions,
        'min_free_memory_mb': ?minFreeMemoryMb,
        'max_cpu_percent': ?maxCpuPercent,
      }),
    );
    if (response.statusCode != 204) {
      throw StateError('The gateway refused the Station settings update.');
    }
  }

  bool canReadAgentRoles(String operationId) =>
      userSession?.operations.any(
        (operation) =>
            operation.operationId == operationId &&
            operation.actions.contains('agent.read'),
      ) ??
      false;

  bool canConfigureAgentRoles(String operationId) =>
      userSession?.operations.any(
        (operation) =>
            operation.operationId == operationId &&
            operation.actions.contains('agent.configure'),
      ) ??
      false;

  Future<List<AgentRoleSummary>> loadAgentRoles(String operationId) async {
    if (demo) {
      return const [
        AgentRoleSummary(
          id: 'case-officer',
          purpose: 'Coordinate routine Mission work.',
          policy: 'Follow the Operation policy.',
          operationOverride: false,
        ),
      ];
    }
    final token = accessToken;
    if (token == null) throw StateError('Sign in before managing Agent roles.');
    final response = await _client.get(
      apiOrigin.resolve('/v1/user/operations/$operationId/agent-roles'),
      headers: {'authorization': 'Bearer $token'},
    );
    if (response.statusCode != 200) {
      throw StateError('The gateway refused Agent role settings.');
    }
    return (jsonDecode(response.body) as List<dynamic>)
        .map((role) => AgentRoleSummary.fromJson(role as Map<String, dynamic>))
        .toList(growable: false);
  }

  Future<void> saveAgentRole(String operationId, AgentRoleSummary role) async {
    if (demo) {
      throw StateError('Agent role changes are unavailable in preview.');
    }
    final token = accessToken;
    if (token == null) throw StateError('Sign in before managing Agent roles.');
    final response = await _client.put(
      apiOrigin.resolve(
        '/v1/user/operations/$operationId/agent-roles/${role.id}',
      ),
      headers: {
        'authorization': 'Bearer $token',
        'content-type': 'application/json',
      },
      body: jsonEncode(role.toJson()),
    );
    if (response.statusCode != 204) {
      throw StateError('The gateway refused the Agent role update.');
    }
  }

  Future<void> deleteAgentRole(String operationId, String roleId) async {
    if (demo) {
      throw StateError('Agent role changes are unavailable in preview.');
    }
    final token = accessToken;
    if (token == null) throw StateError('Sign in before managing Agent roles.');
    final response = await _client.delete(
      apiOrigin.resolve('/v1/user/operations/$operationId/agent-roles/$roleId'),
      headers: {'authorization': 'Bearer $token'},
    );
    if (response.statusCode != 204) {
      throw StateError('The gateway refused the Agent role removal.');
    }
  }

  /// The names of the people who signed in through the gateway, for the pages that show a
  /// principal.
  late final OoPrincipals principals = OoPrincipals(
    lookup: _lookupPeople,
    search: _searchPeople,
  );

  Future<List<OoPerson>> _lookupPeople(List<String> ids) async {
    final token = accessToken;
    if (demo || token == null) return const [];
    final response = await _client.post(
      apiOrigin.resolve('/v1/user/principals'),
      headers: {
        'authorization': 'Bearer $token',
        'content-type': 'application/json',
      },
      body: jsonEncode({'ids': ids}),
    );
    if (response.statusCode != 200) {
      throw _readRefused(response.statusCode, 'people');
    }
    return _people(jsonDecode(response.body) as Map<String, dynamic>);
  }

  Future<OoPrincipalHits> _searchPeople(String text) async {
    final token = accessToken;
    if (demo || token == null) return const OoPrincipalHits();
    final response = await _client.get(
      apiOrigin
          .resolve('/v1/user/principals')
          .replace(queryParameters: {'q': text}),
      headers: {'authorization': 'Bearer $token'},
    );
    if (response.statusCode != 200) {
      throw _readRefused(response.statusCode, 'people');
    }
    final body = jsonDecode(response.body) as Map<String, dynamic>;
    return OoPrincipalHits(
      people: _people(body),
      groups: (body['groups'] as List<dynamic>? ?? const []).cast<String>(),
    );
  }

  static List<OoPerson> _people(Map<String, dynamic> body) => [
    for (final person in body['people'] as List<dynamic>? ?? const [])
      OoPerson.fromJson(person as Map<String, dynamic>),
  ];

  Future<List<AuditEntrySummary>> loadAudit({int? limit}) async {
    if (demo) {
      return auditEntries;
    }
    final token = accessToken;
    if (token == null) {
      throw StateError('Sign in before viewing the audit log.');
    }
    final response = await _client.get(
      apiOrigin
          .resolve('/v1/user/audit')
          .replace(
            queryParameters: {'limit': '${limit ?? limits.pages.audit}'},
          ),
      headers: {'authorization': 'Bearer $token'},
    );
    if (response.statusCode != 200) {
      throw _readRefused(response.statusCode, 'audit records');
    }
    final records = (jsonDecode(response.body) as List<dynamic>)
        .map(
          (record) =>
              AuditEntrySummary.fromJson(record as Map<String, dynamic>),
        )
        .toList(growable: false);
    principals.learn([
      for (final record in records)
        if (record.actorName case final name?)
          OoPerson(id: OoPrincipalRef.parse(record.actor).id, label: name),
    ]);
    auditEntries = records;
    notifyListeners();
    return records;
  }

  /// A read of [path] with the signed-in token; `null` when the gateway did not answer.
  Future<http.Response?> _core(String path) async {
    try {
      return await _client.get(
        apiOrigin.resolve(path),
        headers: {'authorization': 'Bearer $accessToken'},
      );
    } on Object {
      return null;
    }
  }

  /// The timer: reads what the page shown needs now.
  void _tick() {
    if (demo || accessToken == null || _reading) return;
    final cadence = _cadence!;
    final now = ooClock();
    final due = cadence.due(now);
    if (due.isEmpty) return;
    cadence.read(due, now);
    _reading = true;
    unawaited(_read(due).whenComplete(() => _reading = false));
  }

  /// Says which page is shown, so the timer reads what it displays; what it wants and has not
  /// read lately is read now.
  void showPage(OoPage page) {
    final cadence = _cadence;
    if (cadence == null || cadence.page == page) return;
    cadence.page = page;
    _catchUp();
  }

  /// Says whether the tab or window can be seen; on coming back, what the page shows is read
  /// now.
  void setVisible(bool visible) {
    if (this.visible == visible) return;
    this.visible = visible;
    _cadence?.visible = visible;
    if (visible) _catchUp();
  }

  void _catchUp() {
    final cadence = _cadence;
    if (cadence == null || demo || accessToken == null) return;
    final now = ooClock();
    final due = cadence.catchUp(now);
    if (due.isEmpty) return;
    cadence.read(due, now);
    unawaited(_read(due));
  }

  /// Reads the whole board again, as after a change the person made. Each source settles on its
  /// own: a failed read keeps that source's last data and marks it stale, a 403 hides it, and a
  /// 401 ends the sign-in.
  Future<void> refresh() async {
    final now = ooClock();
    final slow = limits.refresh.slow;
    final reads = {
      BoardRead.board,
      BoardRead.missions,
      BoardRead.stations,
      BoardRead.profile,
      BoardRead.heldBriefs,
      BoardRead.attention,
      if (_slowAt == null ||
          slow == null ||
          now.difference(_slowAt!) >= slow) ...{
        BoardRead.proposals,
        BoardRead.greenInk,
      },
    };
    _cadence?.read(reads, now);
    await _read(reads);
  }

  Future<void> _read(Set<BoardRead> reads) async {
    final token = accessToken;
    if (demo || token == null) {
      notifyListeners();
      return;
    }
    try {
      Future<http.Response?> core(BoardRead read, String path) =>
          reads.contains(read) ? _core(path) : Future<http.Response?>.value();
      final responses = await Future.wait([
        core(BoardRead.board, '/v1/board'),
        core(BoardRead.missions, '/v1/missions'),
        core(BoardRead.stations, '/v1/stations'),
        core(BoardRead.profile, '/v1/user/profile'),
        core(BoardRead.attention, '/v1/user/attention'),
      ]);
      if (accessToken != token) return;
      if (responses.any((response) => response?.statusCode == 401)) {
        _signedOut('Your sign-in ended. Sign in again.');
        return;
      }
      var failed = false;
      // Parses a 200 into [source]'s data; anything else leaves the data and marks it.
      void settle(
        BoardSource source,
        http.Response? response,
        void Function(String body) apply,
      ) {
        if (response?.statusCode == 200) {
          try {
            apply(response!.body);
            _live(source);
            return;
          } on Object {
            // An unreadable answer counts as a failed read.
          }
        }
        // A refusal is the person's access, not a failure to reach the gateway.
        if (response?.statusCode != 403) failed = true;
        _failed(source, forbidden: response?.statusCode == 403);
      }

      if (reads.contains(BoardRead.board)) {
        settle(BoardSource.board, responses[0], (body) {
          runs = (jsonDecode(body) as List<dynamic>)
              .map((item) => RunSummary.fromJson(item as Map<String, dynamic>))
              .toList(growable: false);
        });
      }
      if (reads.contains(BoardRead.missions)) {
        settle(BoardSource.missions, responses[1], (body) {
          final missions = (jsonDecode(body) as List<dynamic>)
              .cast<Map<String, dynamic>>()
              .map(WireBoardMission.fromJson)
              .toList(growable: false);
          missionBriefs = missions
              .map(MissionBriefSummary.fromWire)
              .whereType<MissionBriefSummary>()
              .toList(growable: false);
          missionRuns = {
            for (final mission in missions)
              (mission.operationId, mission.missionId): [
                for (final attempt in mission.history)
                  MissionRunSummary.fromWire(attempt),
              ],
          };
          missionConversation = {
            for (final mission in missions)
              if (mission.conversationTokens case final int tokens)
                (mission.operationId, mission.missionId): tokens,
          };
          missionHandles = {
            for (final mission in missions)
              if (mission.handle case final String handle)
                (mission.operationId, mission.missionId): handle,
          };
          missionPending = {
            for (final mission in missions)
              if (mission.pending case final pending?)
                (mission.operationId, mission.missionId):
                    PendingMission.fromWire(pending),
          };
        });
      }
      if (reads.contains(BoardRead.stations)) {
        settle(BoardSource.stations, responses[2], (body) {
          stationBoard = StationBoardSummary.fromJson(
            jsonDecode(body) as Map<String, dynamic>,
          );
        });
      }
      if (reads.contains(BoardRead.profile)) {
        final profile = responses[3];
        if (profile?.statusCode == 200) {
          try {
            userSession = UserSessionSummary.fromJson(
              jsonDecode(profile!.body) as Map<String, dynamic>,
            );
          } on Object {
            failed = true;
          }
        } else {
          failed = true;
        }
      }
      if (reads.contains(BoardRead.attention)) {
        // Not a failure of the board when it is missing: the summary says it is not read.
        final response = responses[4];
        if (response?.statusCode == 200) {
          try {
            attention = AttentionSummary.fromJson(
              jsonDecode(response!.body) as Map<String, dynamic>,
            );
            _live(BoardSource.attention);
          } on Object {
            _failed(BoardSource.attention);
          }
        } else {
          _failed(
            BoardSource.attention,
            forbidden: response?.statusCode == 403,
          );
        }
      }
      if (reads.contains(BoardRead.heldBriefs)) {
        heldBriefs = _settle(
          BoardSource.heldBriefs,
          await _sweep(proposalOperations, loadHeldBriefs),
          heldBriefs,
        );
      }
      if (reads.contains(BoardRead.proposals)) {
        _slowAt = ooClock();
        missionProposals = _settle(
          BoardSource.proposals,
          await _loadAllProposals(),
          missionProposals,
        );
      }
      if (reads.contains(BoardRead.greenInk)) {
        _slowAt = ooClock();
        greenInkRequests = _settle(
          BoardSource.greenInk,
          await _sweep(greenInkOperations, loadGreenInk),
          greenInkRequests,
        );
      }
      if (accessToken != token) return;
      // What is not read this time still counts: its last read failed, and the page says so.
      final down =
          gaps(const [
            BoardSource.board,
            BoardSource.missions,
            BoardSource.stations,
          ]).any(
            (source) => switch (freshness(source)) {
              OoFreshness.stale || OoFreshness.unavailable => true,
              _ => false,
            },
          );
      error = failed || down
          ? 'Could not load Stations from Universal Exports.'
          : null;
    } on Object {
      error = 'Could not load Stations from Universal Exports.';
    } finally {
      loading = false;
      notifyListeners();
    }
  }

  /// Ends the sign-in because the gateway no longer accepts the token: every view of the
  /// board, attention item, open request and Station fact is dropped before the sign-in page
  /// shows, and [why] is said there.
  void _signedOut(String why) {
    _clearBoard();
    loginError = why;
    notifyListeners();
  }

  void _clearBoard() {
    // What the profile kept of this person's own agents goes with the sign-in.
    if (userSession?.personId case final person?) {
      unawaited(forgetAgentsOf(person));
    }
    browserLinks.reset();
    pendingSignIn = null;
    pendingMethods = const [];
    pendingEnds = null;
    accessToken = null;
    _applyWebConfig(null);
    _tokenTimer?.cancel();
    _tokenTimer = null;
    _tokenExpiresAt = null;
    _tokenEndsAt = null;
    signInEnding = null;
    _endIdleQuestion();
    _idleDeadline = null;
    _active = false;
    _cadence?.forget();
    runs = const [];
    missionBriefs = const [];
    missionRuns = const {};
    missionHandles = const {};
    missionConversation = const {};
    missionPending = const {};
    auditEntries = const [];
    heldBriefs = const [];
    missionProposals = const [];
    greenInkRequests = const [];
    attention = null;
    _sourcePages.clear();
    controls = const {};
    requests = const {};
    userSession = null;
    stationBoard = const StationBoardSummary(
      headquartersStation: null,
      stations: [],
    );
    error = null;
    loading = false;
    _slowAt = null;
    _lastGood.clear();
    _unread.clear();
    for (final source in BoardSource.values) {
      _freshness[source] = OoFreshness.loading;
    }
  }

  /// Tokens the Mission's conversation holds, or null when none is reported.
  int? conversationTokens(String operationId, String missionId) =>
      missionConversation[(operationId, missionId)];

  List<MissionRunSummary> history(String operationId, String missionId) =>
      missionRuns[(operationId, missionId)] ?? const [];

  /// What a Mission is called: its handle, else its ID. Routes and links keep the ID.
  String handleOf(String operationId, String missionId) =>
      missionHandles[(operationId, missionId)] ?? missionId;

  /// Whether [id] names the Mission [missionId]: its UID, or its handle compared without case.
  bool names(String operationId, String missionId, String id) =>
      id == missionId ||
      handleOf(operationId, missionId).toLowerCase() == id.toLowerCase();

  /// The UID of the Mission [id] names, in [operationId] when one is given: its UID, or any
  /// handle it had, as Universal Exports looks it up; `null` when it names none this person
  /// may read.
  Future<String?> resolveMission(String? operationId, String id) async {
    if (demo || accessToken == null) return null;
    final response = await _core(
      '/v1/missions?mission=${Uri.encodeQueryComponent(id)}'
      '${operationId == null ? '' : '&operation=${Uri.encodeQueryComponent(operationId)}'}',
    );
    if (response?.statusCode != 200) return null;
    final found = (jsonDecode(response!.body) as List<dynamic>)
        .cast<Map<String, dynamic>>();
    if (found.length != 1) return null;
    final mission = found.single;
    if (mission['handle'] case final String handle) {
      missionHandles = {
        ...missionHandles,
        (mission['operation_id'] as String, mission['mission_id'] as String):
            handle,
      };
    }
    return mission['mission_id'] as String;
  }

  /// Searches the Registry's briefs and outcomes in Universal Exports.
  Future<({List<Map<String, dynamic>> missions, bool more})> searchMissions(
    Map<String, String> filters,
  ) async {
    final query = Uri(queryParameters: filters).query;
    final response = await _core('/v1/missions/search?$query');
    if (response?.statusCode != 200) {
      throw GatewayRefused(response?.statusCode ?? 0, 'Mission search failed.');
    }
    final page = jsonDecode(response!.body) as Map<String, dynamic>;
    return (
      missions: (page['missions'] as List<dynamic>)
          .cast<Map<String, dynamic>>(),
      more: page['more'] as bool,
    );
  }

  /// The Mission [id] names by UID or handle, read from the Registry when the board does not hold it.
  Future<MissionGroup?> findMission(String operationId, String id) async {
    if (demo || accessToken == null) return null;
    final response = await _core(
      '/v1/operations/${Uri.encodeComponent(operationId)}'
      '/missions/${Uri.encodeComponent(id)}',
    );
    if (response?.statusCode == 404) return null;
    if (response?.statusCode != 200) {
      throw GatewayRefused(
        response?.statusCode ?? 0,
        'The Mission could not be read.',
      );
    }
    final mission = WireBoardMission.fromJson(
      jsonDecode(response!.body) as Map<String, dynamic>,
    );
    return MissionGroup(
      operationId: mission.operationId,
      missionId: mission.missionId,
      runs: mission.runs.map(RunSummary.fromWire).toList(growable: false),
      pending: switch (mission.pending) {
        final pending? => PendingMission.fromWire(pending),
        _ => null,
      },
      registryHandle: mission.handle ?? mission.missionId,
      registryHistory: mission.history
          .map(MissionRunSummary.fromWire)
          .toList(growable: false),
    );
  }

  /// Reads a Run that is absent from the board.
  Future<RunSummary?> findRun(String id) async {
    if (demo || accessToken == null) return null;
    final response = await _core('/v1/runs/${Uri.encodeComponent(id)}');
    if (response?.statusCode == 404) return null;
    if (response?.statusCode != 200) {
      throw GatewayRefused(
        response?.statusCode ?? 0,
        'The Run could not be read.',
      );
    }
    return RunSummary.fromJson(
      jsonDecode(response!.body) as Map<String, dynamic>,
    );
  }

  /// The Mission's `revision` from its own route: what a delete names to be refused when the
  /// Mission has changed since the person saw it. `null` when the gateway names none.
  Future<int?> missionRevision(String operationId, String missionId) async {
    if (demo) return null;
    final response = await _userRequest(
      'GET',
      '/v1/operations/${Uri.encodeComponent(operationId)}'
          '/missions/${Uri.encodeComponent(missionId)}',
    );
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        'The gateway refused the Mission (HTTP ${response.statusCode}).',
      );
    }
    return WireBoardMission.fromJson(
      jsonDecode(response.body) as Map<String, dynamic>,
    ).revision;
  }

  /// Deletes the settled Mission [missionId] of [operationId] with everything kept by it, and
  /// reads the board again. A refusal (a Mission that is not settled, a person without
  /// `mission.delete`) is a [GatewayRefused] in Universal Exports' own words.
  ///
  /// [ifRevision] is the Mission's `revision` as the person saw it; the gateway refuses the
  /// delete when the Mission has moved on since.
  Future<void> deleteMission({
    required String operationId,
    required String missionId,
    int? ifRevision,
  }) async {
    if (demo) throw StateError('Deleting a Mission is unavailable in preview.');
    final response = await _userRequest(
      'DELETE',
      '/v1/user/operations/${Uri.encodeComponent(operationId)}'
          '/missions/${Uri.encodeComponent(missionId)}'
          '${ifRevision == null ? '' : '?if_revision=$ifRevision'}',
    );
    _requireDeleted(response, 'delete the Mission');
    missionHandles = {
      for (final entry in missionHandles.entries)
        if (entry.key != (operationId, missionId)) entry.key: entry.value,
    };
    missionRuns = {
      for (final entry in missionRuns.entries)
        if (entry.key != (operationId, missionId)) entry.key: entry.value,
    };
    notifyListeners();
    await refresh();
  }

  /// Deletes the ended Run [runId] (AI6's ID) of [operationId] with its final report and context;
  /// its Mission stays. Refusals are as for [deleteMission].
  Future<void> deleteRun({
    required String operationId,
    required String missionId,
    required String runId,
  }) async {
    if (demo) throw StateError('Deleting a Run is unavailable in preview.');
    final response = await _userRequest(
      'DELETE',
      '/v1/user/runs/${Uri.encodeComponent(runId)}',
    );
    _requireDeleted(response, 'delete the Run');
    final key = (operationId, missionId);
    if (missionRuns[key] case final runs?) {
      missionRuns = {
        ...missionRuns,
        key: [
          for (final run in runs)
            if (run.runId != runId) run,
        ],
      };
    }
    notifyListeners();
    await refresh();
  }

  void _requireDeleted(http.Response response, String what) {
    if (response.statusCode == 200) return;
    String? words;
    try {
      words =
          (jsonDecode(response.body) as Map<String, dynamic>)['error']
              as String?;
    } on Object {
      words = null;
    }
    throw GatewayRefused(
      response.statusCode,
      words ?? 'The gateway refused to $what (HTTP ${response.statusCode}).',
    );
  }

  /// Gives a Mission the handle [handle]; its UID, and every route to it, stays. A refusal is
  /// a [GatewayRefused] in Universal Exports' own words.
  Future<String> renameMission({
    required String operationId,
    required String missionId,
    required String handle,
  }) async {
    if (demo) throw StateError('Renaming a Mission is unavailable in preview.');
    final response = await _userRequest(
      'POST',
      '/v1/user/operations/${Uri.encodeComponent(operationId)}'
          '/missions/${Uri.encodeComponent(missionId)}/rename',
      body: {'handle': handle},
    );
    if (response.statusCode != 200) {
      String? words;
      try {
        words =
            (jsonDecode(response.body) as Map<String, dynamic>)['error']
                as String?;
      } on Object {
        words = null;
      }
      throw GatewayRefused(
        response.statusCode,
        words ??
            'The gateway refused the rename (HTTP ${response.statusCode}).',
      );
    }
    final renamed = jsonDecode(response.body) as Map<String, dynamic>;
    final now = renamed['handle'] as String;
    missionHandles = {...missionHandles, (operationId, missionId): now};
    notifyListeners();
    return now;
  }

  /// The latest run at a Mission with its final report, which only the Mission's own detail
  /// carries; `null` before one is recorded and in preview.
  Future<MissionRunSummary?> loadLatestRun(
    String operationId,
    String missionId,
  ) async {
    if (demo) return currentRun(operationId, missionId);
    final response = await _userRequest(
      'GET',
      '/v1/operations/${Uri.encodeComponent(operationId)}'
          '/missions/${Uri.encodeComponent(missionId)}',
    );
    if (response.statusCode == 404) return null;
    if (response.statusCode != 200) {
      throw GatewayRefused(
        response.statusCode,
        'The gateway refused the Mission.',
      );
    }
    final mission = WireBoardMission.fromJson(
      jsonDecode(response.body) as Map<String, dynamic>,
    );
    return mission.history
        .map(MissionRunSummary.fromWire)
        .fold<MissionRunSummary?>(
          null,
          (latest, attempt) => latest == null || attempt.number > latest.number
              ? attempt
              : latest,
        );
  }

  /// Says what the person found when they checked a Mission's outcome: `confirmed`, `disputed`
  /// or `failed-verification`.
  Future<void> giveVerdict({
    required String operationId,
    required String missionId,
    required String verdict,
    String? note,
  }) async {
    if (demo) throw StateError('A verdict is unavailable in preview.');
    final response = await _userRequest(
      'POST',
      '/v1/user/operations/${Uri.encodeComponent(operationId)}'
          '/missions/${Uri.encodeComponent(missionId)}/verdict',
      body: {'verdict': verdict, 'note': ?note},
    );
    if (response.statusCode != 200) {
      String? words;
      try {
        words =
            (jsonDecode(response.body) as Map<String, dynamic>)['error']
                as String?;
      } on Object {
        words = null;
      }
      throw GatewayRefused(
        response.statusCode,
        words ??
            'The gateway refused the verdict (HTTP ${response.statusCode}).',
      );
    }
    await refresh();
  }

  /// Asks the Station to probe a verifying Mission's deliverables; the findings arrive on the
  /// run's evidence once it has run them.
  Future<void> probeMission({
    required String operationId,
    required String missionId,
  }) async {
    if (demo) throw StateError('A probe is unavailable in preview.');
    final response = await _userRequest(
      'POST',
      '/v1/user/operations/${Uri.encodeComponent(operationId)}'
          '/missions/${Uri.encodeComponent(missionId)}/probe',
      body: const <String, Object?>{},
    );
    _requireOk(response, 'the probe');
  }

  /// Decides a verifying Mission: `done`, `redispatch` (with an optional [amendment] for the
  /// next run) or `failed`, each with its [reason]. Returns the decision as recorded, with
  /// the run it is on.
  Future<Map<String, dynamic>> verifyMission({
    required String operationId,
    required String missionId,
    required String decision,
    required String reason,
    String? amendment,
  }) async {
    if (demo) throw StateError('A decision is unavailable in preview.');
    final response = await _userRequest(
      'POST',
      '/v1/user/operations/${Uri.encodeComponent(operationId)}'
          '/missions/${Uri.encodeComponent(missionId)}/verify',
      body: {'decision': decision, 'reason': reason, 'amendment': ?amendment},
    );
    _requireOk(response, 'the decision');
    await refresh();
    return jsonDecode(response.body) as Map<String, dynamic>;
  }

  /// The Mission's state on the board now, or `null` when the board does not list it.
  String? missionState(String operationId, String missionId) {
    for (final mission in missionGroups()) {
      if (mission.operationId == operationId &&
          mission.missionId == missionId) {
        return mission.state;
      }
    }
    return null;
  }

  /// Throws the gateway's own words when [response] is not a 200.
  void _requireOk(http.Response response, String what) {
    if (response.statusCode == 200) return;
    String? words;
    try {
      words =
          (jsonDecode(response.body) as Map<String, dynamic>)['error']
              as String?;
    } on Object {
      words = null;
    }
    throw GatewayRefused(
      response.statusCode,
      words ?? 'The gateway refused $what (HTTP ${response.statusCode}).',
    );
  }

  /// The latest run at a Mission, whose Run sets its state; `null` before one is
  /// recorded.
  MissionRunSummary? currentRun(String operationId, String missionId) =>
      history(operationId, missionId).fold<MissionRunSummary?>(
        null,
        (latest, attempt) =>
            latest == null || attempt.number > latest.number ? attempt : latest,
      );

  MissionBriefSummary? missionBrief(String operationId, String missionId) =>
      missionBriefs
          .where(
            (mission) =>
                mission.operationId == operationId &&
                mission.missionId == missionId,
          )
          .firstOrNull;

  /// Queues a Mission of [operationId] from a brief, as the person writes it; answers its ID.
  /// The gateway answers `202`, and the board is read again so the Mission shows.
  Future<String> createMission({
    required String operationId,
    required String title,
    required String prompt,
  }) async {
    if (demo) {
      throw StateError('Mission creation is unavailable in preview mode.');
    }
    final token = accessToken;
    if (token == null) throw StateError('Sign in before creating a Mission.');
    final response = await _client.post(
      apiOrigin.resolve(
        '/v1/user/operations/${Uri.encodeComponent(operationId)}/missions',
      ),
      headers: {
        'authorization': 'Bearer $token',
        'content-type': 'application/json',
      },
      body: jsonEncode({'title': title, 'prompt': prompt}),
    );
    if (response.statusCode != 202) {
      throw StateError('The gateway refused the Mission brief.');
    }
    final body = jsonDecode(response.body) as Map<String, dynamic>;
    await refresh();
    return body['mission_id'] as String;
  }

  Future<void> login(String name, String secret) async {
    await _login({'name': name, 'secret': secret});
  }

  Future<void> loginViaProxy() async {
    await _login(const <String, Object>{});
  }

  /// Takes the sign-in a `202` says waits for its next step.
  void _waitForNextStep(http.Response response) {
    final body = jsonDecode(response.body) as Map<String, dynamic>;
    pendingSignIn = body['pending'] as String;
    pendingMethods = (body['methods'] as List<dynamic>).cast<String>();
    final seconds = (body['expires_in'] as num?)?.toDouble();
    pendingEnds = seconds == null
        ? null
        : ooClock().add(Duration(milliseconds: (seconds * 1000).round()));
  }

  /// Gives the waiting sign-in its next step: a one-time code, or with [recovery] a recovery
  /// code. The code goes only to the gateway and is kept nowhere.
  Future<void> loginCode(String code, {bool recovery = false}) async {
    final pending = pendingSignIn;
    if (pending == null) return;
    loginError = null;
    loginRetryAt = null;
    notifyListeners();
    try {
      final response = await _client.post(
        apiOrigin.resolve('/v1/auth/login'),
        headers: {'content-type': 'application/json'},
        body: jsonEncode({
          'pending': pending,
          'method': recovery ? 'recovery_code' : 'totp',
          'secret': code,
        }),
      );
      switch (response.statusCode) {
        case 201:
          pendingSignIn = null;
          pendingMethods = const [];
          pendingEnds = null;
          await _signedIn(jsonDecode(response.body) as Map<String, dynamic>);
          return;
        case 202:
          _waitForNextStep(response);
        case 401:
          loginError =
              'That code did not work, or the sign-in ran out. Try again, or '
              'start again.';
        default:
          _loginRefused(response, proxy: false);
      }
    } on Object {
      loginError = 'Could not connect to Universal Exports.';
    }
    notifyListeners();
  }

  /// Gives up the waiting sign-in, back to the password.
  void cancelPendingSignIn() {
    pendingSignIn = null;
    pendingMethods = const [];
    pendingEnds = null;
    loginError = null;
    notifyListeners();
  }

  /// What `POST /v1/auth/login` accepts here; [SignInMethods.unknown] when the gateway does
  /// not say, and a try then finds out.
  Future<SignInMethods> loadSignInMethods() async {
    try {
      final response = await _client.get(apiOrigin.resolve('/v1/auth/methods'));
      if (response.statusCode != 200) return SignInMethods.unknown;
      return SignInMethods.fromJson(
        jsonDecode(response.body) as Map<String, dynamic>,
      );
    } on Object {
      return SignInMethods.unknown;
    }
  }

  Future<void> _login(Map<String, Object> credentials) async {
    loginError = null;
    loginRetryAt = null;
    notifyListeners();
    try {
      final response = await _client.post(
        apiOrigin.resolve('/v1/auth/login'),
        headers: {'content-type': 'application/json'},
        body: jsonEncode(credentials),
      );
      if (response.statusCode == 202) {
        _waitForNextStep(response);
        notifyListeners();
        return;
      }
      if (response.statusCode != 201) {
        _loginRefused(response, proxy: credentials.isEmpty);
        notifyListeners();
        return;
      }
      await _signedIn(jsonDecode(response.body) as Map<String, dynamic>);
    } on Object {
      _tokenTimer?.cancel();
      accessToken = null;
      loginError = 'Could not connect to Universal Exports.';
      loading = false;
      notifyListeners();
    }
  }

  /// Comes back from a page reload: asks the gateway for a token on the strength of the run
  /// cookie, which the browser sends and this code cannot read. Anything but a token means
  /// nobody is signed in, which is no error to tell anyone about.
  Future<void> resumeSignIn() async {
    if (demo || accessToken != null) return;
    resuming = true;
    notifyListeners();
    try {
      final response = await _client.post(apiOrigin.resolve('/v1/auth/resume'));
      if (response.statusCode == 201) {
        await _signedIn(jsonDecode(response.body) as Map<String, dynamic>);
      }
    } on Object {
      _tokenTimer?.cancel();
      accessToken = null;
    } finally {
      resuming = false;
      notifyListeners();
    }
  }

  /// Takes the token of a gateway's answer and reads the board with it.
  Future<void> _signedIn(Map<String, dynamic> body) async {
    await runtimeReady;
    final token = accessToken = body['token'] as String;
    if (webConfig != null) {
      _poll?.cancel();
      OoConfig? personal;
      try {
        final saved = await _readOoPreferences();
        if (saved != null) personal = OoConfig.fromDocument({'oo': saved});
      } on Object {
        // Public settings keep the app available. The editor surfaces the read error and can retry.
      }
      if (accessToken != token) return;
      _applyWebConfig(personal);
    }
    _active = true;
    _tokenTimes(body);
    loading = true;
    await refresh();
    if (accessToken != token) return;
    try {
      await _personAppearance?.restore(this, token: token);
    } on Object {
      // Browser storage unavailable: the account settings stand.
    }
  }

  /// Takes the token's times from a gateway's answer and sets its next step.
  void _tokenTimes(Map<String, dynamic> body) {
    _tokenExpiresAt = (body['expires_at'] as num?)?.toDouble();
    _tokenEndsAt = (body['ends_at'] as num?)?.toDouble();
    _tokenTimer?.cancel();
    _tokenTimer = null;
    _endIdleQuestion();
    _idleDeadline = null;
    final before = limits.refresh.renewBefore;
    final expiresAt = _tokenExpiresAt;
    final seconds = (body['expires_in'] as num?)?.toDouble();
    if (before == null || expiresAt == null || seconds == null) return;
    // The idle limit is read off the gateway's own timeline, like `expires_in`, never off this
    // machine's clock.
    final idleAt = (body['idle_ends_at'] as num?)?.toDouble();
    final idleLeft = idleAt == null ? seconds : seconds + (idleAt - expiresAt);
    _idleDeadline = ooClock().add(
      Duration(milliseconds: (idleLeft * 1000).round()),
    );
    // From what the gateway says is left, not `expires_at`: this machine's clock may be hours
    // out, which would renew too late or ask again as soon as each answer came.
    final left = Duration(milliseconds: (seconds * 1000).round());
    final ends = ooClock().add(left);
    final wait = left - before;
    final endsAt = _tokenEndsAt;
    if (endsAt != null && expiresAt >= endsAt) {
      _tokenTimer = Timer(wait, () {
        signInEnding = ends;
        notifyListeners();
      });
      return;
    }
    // A lifetime shorter than `renew_before` is renewed halfway through: renewing at once would
    // ask again as soon as each answer came.
    _tokenTimer = Timer(
      left > Duration.zero
          ? (wait > Duration.zero ? wait : left ~/ 2)
          : limits.refresh.runs ?? limits.refresh.renewRetry,
      left > Duration.zero ? _renewDue : _renewToken,
    );
  }

  /// Asks for more time on the same token (`POST /v1/auth/renew`). Nothing bound to its value
  /// changes, so the chat keeps its socket. Only a 401 ends the sign-in; anything else is tried
  /// again, until the token has ended and the gateway says so.
  Future<void> _renewToken() async {
    final token = accessToken;
    if (token == null) return;
    http.Response? response;
    try {
      response = await _client.post(
        apiOrigin.resolve('/v1/auth/renew'),
        headers: {'authorization': 'Bearer $token'},
      );
    } on Object {
      // Tried again below.
    }
    if (accessToken != token) return;
    if (response?.statusCode == 401) {
      _signedOut('Your sign-in ended. Sign in again.');
      return;
    }
    if (response?.statusCode == 200) {
      try {
        _tokenTimes(jsonDecode(response!.body) as Map<String, dynamic>);
        renewals.value++;
        return;
      } on Object {
        // An unreadable answer counts as a failed one.
      }
    }
    _tokenTimer = Timer(
      limits.refresh.runs ?? limits.refresh.renewRetry,
      _renewToken,
    );
  }

  /// Says why a try was refused. The same words for a wrong password and an unknown account,
  /// as the gateway answers both the same; a `403` is its `public_origin` or its reverse proxy,
  /// not the person.
  void _loginRefused(http.Response response, {required bool proxy}) {
    switch (response.statusCode) {
      case 429:
        final wait = int.tryParse(response.headers['retry-after'] ?? '');
        if (wait != null && wait > 0) {
          loginRetryAt = ooClock().add(Duration(seconds: wait));
        } else {
          loginError = 'Too many sign-in tries. Wait a while and try again.';
        }
      case 403:
        loginError =
            'Universal Exports does not accept sign-in from this address. An administrator can '
            'check its public origin and reverse proxy.';
      case 401 when !proxy:
        loginError = 'That account and password did not work.';
      case >= 500:
        loginError = 'Universal Exports could not check the sign-in. Try again, or ask an administrator.';
      default:
        loginError = proxy
            ? 'Organization sign-in was rejected. Open Outer Office through your authenticated organization proxy and check its gateway configuration.'
            : 'Universal Exports refused the sign-in (HTTP ${response.statusCode}).';
    }
  }

  Future<void> logout() async {
    final token = accessToken;
    _clearBoard();
    loginError = null;
    loginRetryAt = null;
    notifyListeners();
    if (token != null) {
      try {
        await _client.post(
          apiOrigin.resolve('/v1/auth/logout'),
          headers: {'authorization': 'Bearer $token'},
        );
      } on Object {
        // The in-memory credential is cleared even when the gateway is offline.
      }
    }
  }

  Future<String?> prepareRunSocket(
    RunSummary run, {
    required bool write,
  }) async {
    final token = accessToken;
    if (token == null) throw StateError('Sign in before opening a Run.');
    if (kIsWeb && apiOrigin.origin != Uri.base.origin) {
      throw StateError('Web Run views require the same gateway origin.');
    }
    final grant = await _client.post(
      apiOrigin.resolve('/v1/user/attach-grants'),
      headers: {
        'authorization': 'Bearer $token',
        'content-type': 'application/json',
      },
      body: jsonEncode({
        'operation_id': run.operationId,
        'mission_id': run.missionId,
        'run_id': run.runId,
        'mode': write ? 'write' : 'read',
      }),
    );
    if (grant.statusCode != 201) {
      throw StateError('The gateway refused the Run attachment.');
    }
    final grantToken =
        (jsonDecode(grant.body) as Map<String, dynamic>)['token'] as String;
    final headers = <String, String>{'content-type': 'application/json'};
    if (!kIsWeb) {
      headers['origin'] = apiOrigin.origin;
      headers['x-forwarded-proto'] = 'https';
    }
    final exchange = await _client.post(
      apiOrigin.resolve('/v1/attach'),
      headers: headers,
      body: jsonEncode({'token': grantToken}),
    );
    if (exchange.statusCode != 204) {
      throw StateError('The gateway refused the Run attachment.');
    }
    if (kIsWeb) return null;
    final setCookie = exchange.headers['set-cookie'];
    final cookie = setCookie == null
        ? null
        : RegExp(r'(?:^|;\s*)ai6_attach=([^;]+)').firstMatch(setCookie);
    if (cookie == null) {
      throw StateError('The gateway did not issue a Session cookie.');
    }
    return 'ai6_attach=${cookie.group(1)}';
  }

  void applyLifecycle(
    String runId,
    String state,
    int sequence, {
    String? reason,
  }) {
    final index = runs.indexWhere((item) => item.runId == runId);
    if (index < 0 || sequence <= runs[index].sequence) return;
    final updated = runs.toList();
    updated[index] = runs[index].copyWith(
      state: state,
      sequence: sequence,
      reason: reason,
    );
    runs = List.unmodifiable(updated);
    notifyListeners();
  }

  @override
  void dispose() {
    _poll?.cancel();
    browserLinks.reset();
    _tokenTimer?.cancel();
    _idleTimer?.cancel();
    renewals.dispose();
    _client.close();
    super.dispose();
  }
}

/// What `POST /v1/auth/login` accepts, as `GET /v1/auth/methods` says.
class SignInMethods {
  const SignInMethods({required this.password, required this.proxy});

  /// Before the gateway answers, or when it cannot: the form.
  static const unknown = SignInMethods(password: true, proxy: false);

  /// A name and a secret.
  final bool password;

  /// An identity the reverse proxy asserts.
  final bool proxy;

  factory SignInMethods.fromJson(Map<String, dynamic> json) {
    final methods = json['methods'] as List<dynamic>;
    return SignInMethods(
      password: methods.contains('password'),
      proxy: methods.contains('proxy'),
    );
  }
}

class StationBoardSummary {
  const StationBoardSummary({
    required this.headquartersStation,
    required this.stations,
    this.gatewaySettingsStatus = const [],
  });

  final String? headquartersStation;
  final List<StationSummary> stations;
  final List<SettingsNotice> gatewaySettingsStatus;

  factory StationBoardSummary.fromJson(Map<String, dynamic> json) =>
      StationBoardSummary.fromWire(WireStationBoard.fromJson(json));

  factory StationBoardSummary.fromWire(WireStationBoard wire) =>
      StationBoardSummary(
        headquartersStation: wire.headquartersStation,
        gatewaySettingsStatus: [
          for (final notice in wire.gatewaySettingsStatus)
            ?SettingsNotice.classified(notice.classValue, notice.text),
        ],
        stations: wire.stations
            .map(StationSummary.fromWire)
            .toList(growable: false),
      );
}

class StationSummary {
  const StationSummary({
    required this.stationId,
    required this.healthy,
    required this.headquarters,
    required this.seen,
    required this.roles,
    required this.running,
    required this.capacity,
    required this.operations,
    this.handlers = const [],
    this.theaters = const [],
    this.resources,
    this.config,
    this.headOfStation,
    this.issuesWeakened = const [],
    this.peersWeakened = const [],
    this.settingsStatus = const [],
    this.degraded = const [],
  });

  /// What keeps the Station from being whole while it runs; empty when it is whole.
  final List<StationDegradation> degraded;

  /// The Agent handlers it has loaded.
  final List<String> handlers;

  /// Lines naming each Operation's issue settings looser than the default.
  final List<String> issuesWeakened;

  /// Lines naming `[peers]` settings looser than the strict defaults.
  final List<String> peersWeakened;
  final List<SettingsNotice> settingsStatus;

  final String stationId;
  final bool healthy;
  final bool headquarters;
  final double seen;
  final List<String> roles;
  final int running;
  final int capacity;
  final List<String> operations;
  final List<TheaterSummary> theaters;

  /// The host's CPUs, load and memory; `null` from a Station that does not report them.
  final HostResources? resources;

  /// The roster revision the Station runs and what it refused; `null` when not reported.
  final StationConfigStatus? config;

  /// The latest report its Chief of Station filed; `null` until one is filed.
  final StationLogReport? headOfStation;

  factory StationSummary.fromJson(Map<String, dynamic> json) =>
      StationSummary.fromWire(WireStationBoardStations.fromJson(json));

  factory StationSummary.fromWire(WireStationBoardStations wire) =>
      StationSummary(
        stationId: wire.stationId,
        healthy: wire.healthy,
        headquarters: wire.headquarters,
        seen: wire.seen,
        roles: wire.roles,
        running: wire.running,
        capacity: wire.capacity,
        operations: wire.operations,
        handlers: wire.handlers,
        theaters: wire.theaters
            .map(TheaterSummary.fromWire)
            .toList(growable: false),
        resources: switch (wire.resources) {
          final resources? => HostResources.fromWire(resources),
          _ => null,
        },
        config: switch (wire.config) {
          final config? => StationConfigStatus.fromWire(config),
          _ => null,
        },
        headOfStation: switch (wire.headOfStation) {
          final report? => StationLogReport.fromWire(report),
          _ => null,
        },
        issuesWeakened: wire.issuesWeakened,
        peersWeakened: wire.peersWeakened,
        settingsStatus: [
          for (final notice in wire.settingsStatus)
            ?SettingsNotice.classified(notice.classValue, notice.text),
        ],
        degraded: wire.degraded
            .map(StationDegradation.fromWire)
            .toList(growable: false),
      );
}

class StationPairingOptions {
  const StationPairingOptions({
    required this.invitation,
    required this.device,
    required this.pin,
    required this.pinAttempts,
  });

  final bool invitation;
  final bool device;
  final bool pin;
  final int pinAttempts;

  factory StationPairingOptions.fromJson(Map<String, dynamic> json) =>
      StationPairingOptions(
        invitation: json['invitation'] as bool? ?? false,
        device: json['device'] as bool? ?? false,
        pin: json['pin'] as bool? ?? false,
        pinAttempts: json['pin_attempts'] as int? ?? 1,
      );
}

class StationPairingSlot {
  const StationPairingSlot({
    required this.slot,
    required this.id,
    this.source,
    required this.expires,
  });

  final int slot;
  final String id;
  final String? source;
  final double expires;

  factory StationPairingSlot.fromJson(Map<String, dynamic> json) =>
      StationPairingSlot(
        slot: json['slot'] as int,
        id: json['id'] as String,
        source: json['source'] as String?,
        expires: (json['expires'] as num).toDouble(),
      );
}

class StationPairingStatus {
  const StationPairingStatus({
    required this.stationId,
    required this.listening,
    this.peerId,
    this.listen,
    required this.options,
    this.pinExpires,
    this.slots = const [],
    this.peersWeakened = const [],
  });

  final String stationId;
  final bool listening;
  final String? peerId;
  final String? listen;
  final StationPairingOptions options;
  final double? pinExpires;
  final List<StationPairingSlot> slots;
  final List<String> peersWeakened;

  factory StationPairingStatus.fromJson(Map<String, dynamic> json) =>
      StationPairingStatus(
        stationId: json['station_id'] as String,
        listening: json['listening'] as bool? ?? false,
        peerId: json['peer_id'] as String?,
        listen: json['listen'] as String?,
        options: StationPairingOptions.fromJson(
          (json['options'] as Map<String, dynamic>?) ?? const {},
        ),
        pinExpires: (json['pin'] as Map<String, dynamic>?)?['expires'] is num
            ? ((json['pin'] as Map<String, dynamic>)['expires'] as num)
                  .toDouble()
            : null,
        slots: ((json['slots'] as List<dynamic>?) ?? const [])
            .map(
              (item) =>
                  StationPairingSlot.fromJson(item as Map<String, dynamic>),
            )
            .toList(growable: false),
        peersWeakened: ((json['peers_weakened'] as List<dynamic>?) ?? const [])
            .cast<String>(),
      );
}

class StationPairingInvitation {
  const StationPairingInvitation({
    required this.stationId,
    required this.id,
    required this.link,
    required this.uses,
    required this.validFor,
    this.expires,
  });

  final String stationId;
  final String id;
  final String link;
  final int uses;
  final String validFor;
  final double? expires;

  factory StationPairingInvitation.fromJson(Map<String, dynamic> json) =>
      StationPairingInvitation(
        stationId: json['station_id'] as String,
        id: json['id'] as String,
        link: json['link'] as String,
        uses: json['uses'] as int? ?? 1,
        validFor: json['valid_for'] as String? ?? '1h',
        expires: (json['expires'] as num?)?.toDouble(),
      );
}

class StationPairingPin {
  const StationPairingPin({
    required this.stationId,
    required this.pin,
    required this.expires,
    required this.pinAttempts,
  });

  final String stationId;
  final String pin;
  final double expires;
  final int pinAttempts;

  factory StationPairingPin.fromJson(Map<String, dynamic> json) =>
      StationPairingPin(
        stationId: json['station_id'] as String,
        pin: json['pin'] as String,
        expires: (json['expires'] as num).toDouble(),
        pinAttempts: json['pin_attempts'] as int? ?? 1,
      );
}

class StationPairingDevice {
  const StationPairingDevice({
    required this.stationId,
    required this.id,
    this.source,
    required this.label,
    required this.expires,
  });

  final String stationId;
  final String id;
  final String? source;
  final String label;
  final double expires;

  factory StationPairingDevice.fromJson(Map<String, dynamic> json) =>
      StationPairingDevice(
        stationId: json['station_id'] as String,
        id: json['id'] as String,
        source: json['source'] as String?,
        label: json['label'] as String? ?? '',
        expires: (json['expires'] as num).toDouble(),
      );
}

/// One thing that keeps a Station from being whole: a refused library, a Source it cannot poll
/// or write to, Runs making no progress.
class StationDegradation {
  const StationDegradation({
    required this.kind,
    required this.subject,
    required this.reason,
    this.depends = const [],
  });

  /// `library`, `source-poll`, `source-write` or `sessions`.
  final String kind;

  /// The library file, the Source or the Station's Runs.
  final String subject;
  final String reason;

  /// What cannot work while it lasts.
  final List<String> depends;

  String get description =>
      '$kind $subject: $reason'
      '${depends.isEmpty ? '' : ' (needed by ${depends.join('; ')})'}';

  factory StationDegradation.fromWire(WireStationBoardStationsDegraded wire) =>
      StationDegradation(
        kind: wire.kind,
        subject: wire.subject,
        reason: wire.reason,
        depends: wire.depends,
      );
}

/// One thing a Chief of Station round found on its Station.
class StationLogFinding {
  const StationLogFinding({
    required this.kind,
    required this.severity,
    required this.text,
  });

  /// `disk`, `theater`, `safe-house`, `provider` or `other`.
  final String kind;

  /// `info`, `warning` or `critical`.
  final String severity;
  final String text;

  factory StationLogFinding.fromWire(
    WireStationBoardStationsHeadOfStationFindings wire,
  ) => StationLogFinding(
    kind: wire.kind,
    severity: wire.severity,
    text: wire.text,
  );
}

/// A report a Station's Chief of Station filed in its logbook.
class StationLogReport {
  const StationLogReport({
    required this.at,
    required this.summary,
    this.findings = const [],
    this.agent,
  });

  /// When it was filed, as Unix seconds.
  final int at;
  final String summary;
  final List<StationLogFinding> findings;
  final String? agent;

  factory StationLogReport.fromWire(
    WireStationBoardStationsHeadOfStation wire,
  ) => StationLogReport(
    at: wire.at,
    summary: wire.summary,
    findings: wire.findings
        .map(StationLogFinding.fromWire)
        .toList(growable: false),
    agent: wire.agent,
  );

  /// `Chief of Station 007 · 14:05`, in local time.
  String get heading {
    final filed = DateTime.fromMillisecondsSinceEpoch(
      at * 1000,
      isUtc: true,
    ).toLocal();
    String two(int value) => value.toString().padLeft(2, '0');
    return [
      if (agent case final agent? when agent.isNotEmpty)
        'Chief of Station $agent'
      else
        'Chief of Station',
      '${two(filed.hour)}:${two(filed.minute)}',
    ].join(' · ');
  }
}

/// What a Station's transport can do on a Theater.
class TheaterCapabilities {
  const TheaterCapabilities({
    this.terminal = false,
    this.run = false,
    this.files = false,
    this.forward = false,
    this.os,
    this.arch,
    this.notes = const [],
  });

  final bool terminal;
  final bool run;
  final bool files;
  final bool forward;
  final String? os;
  final String? arch;

  /// Facts the transport wants an operator to see, such as a host key to pin.
  final List<String> notes;

  factory TheaterCapabilities.fromWire(
    WireStationBoardStationsTheatersCapabilities wire,
  ) => TheaterCapabilities(
    terminal: wire.terminal ?? false,
    run: wire.run ?? false,
    files: wire.files ?? false,
    forward: wire.forward ?? false,
    os: wire.os,
    arch: wire.arch,
    notes: wire.notes,
  );

  /// The abilities that are present, then the host's platform.
  String get description {
    final can = [
      if (terminal) 'terminal',
      if (run) 'run',
      if (files) 'files',
      if (forward) 'forward',
    ];
    final platform = [os, arch].whereType<String>().join('/');
    return [
      can.isEmpty ? 'no abilities reported' : can.join(', '),
      if (platform.isNotEmpty) platform,
    ].join(' · ');
  }
}

/// A Station host's or Theater's CPUs, load and memory as last sampled. A figure that was
/// not reported is `null` and shows as unknown.
class HostResources {
  const HostResources({
    required this.sampledAt,
    this.cpus,
    this.cpuPercent,
    this.load1m,
    this.memoryTotalMb,
    this.memoryAvailableMb,
  });

  final double? cpus;
  final double? cpuPercent;
  final double? load1m;
  final int? memoryTotalMb;
  final int? memoryAvailableMb;

  /// When it was sampled, as Unix seconds.
  final int sampledAt;

  factory HostResources.fromWire(WireStationBoardStationsResources wire) =>
      HostResources(
        cpus: wire.cpus,
        cpuPercent: wire.cpuPercent,
        load1m: wire.load1m,
        memoryTotalMb: wire.memoryTotalMb,
        memoryAvailableMb: wire.memoryAvailableMb,
        sampledAt: wire.sampledAt ?? 0,
      );

  static String _number(double value) => value == value.roundToDouble()
      ? value.toStringAsFixed(0)
      : value.toStringAsFixed(1);

  static String _size(int mb) =>
      mb < 1024 ? '$mb MiB' : '${(mb / 1024).toStringAsFixed(1)} GiB';

  /// When it was sampled, as local `HH:MM:SS`.
  String get sampledTime {
    final at = DateTime.fromMillisecondsSinceEpoch(
      sampledAt * 1000,
      isUtc: true,
    ).toLocal();
    String two(int value) => value.toString().padLeft(2, '0');
    return '${two(at.hour)}:${two(at.minute)}:${two(at.second)}';
  }

  /// `8 CPUs · 23% busy · load 1.20 · 9.1 GiB free of 15.5 GiB · sampled 14:05:03`.
  String get description {
    final memory = switch ((memoryAvailableMb, memoryTotalMb)) {
      (final int free, final int total) =>
        '${_size(free)} free of ${_size(total)}',
      (null, final int total) => 'free memory unknown of ${_size(total)}',
      _ => 'memory unknown',
    };
    return [
      cpus == null ? 'CPUs unknown' : '${_number(cpus!)} CPUs',
      cpuPercent == null ? 'CPU busy unknown' : '${_number(cpuPercent!)}% busy',
      if (load1m != null) 'load ${load1m!.toStringAsFixed(2)}',
      memory,
      'sampled $sampledTime',
    ].join(' · ');
  }
}

/// The gateway answered a read with a status other than 200.
class GatewayRefused implements Exception {
  const GatewayRefused(this.statusCode, this.message);

  final int statusCode;
  final String message;

  @override
  String toString() => message;
}

/// A read the gateway refused with 403: the account lacks the action, which is not a fault.
class ReadForbidden extends StateError {
  ReadForbidden(super.message);
}

/// What reading one list from each of several Operations gave.
class _Sweep<T> {
  const _Sweep(this.items, this.asked, this.refused, this.unread);

  final List<T> items;

  /// How many Operations were read, and how many the gateway refused (403).
  final int asked;
  final int refused;

  /// The Operations that failed otherwise, each with why: not found, refused or unreachable.
  final Map<String, String> unread;

  int get failed => unread.length;
}

/// Why a read of an Operation failed, in a few words.
String _unreadWhy(Object error) => switch (error) {
  GatewayRefused(statusCode: 404) => 'not found',
  GatewayRefused() => 'refused',
  _ => 'unreachable',
};

/// The gateway answered 403 to a placement preview: the person may not see where an
/// Operation's Missions would run.
class PlacementForbidden implements Exception {
  const PlacementForbidden();

  @override
  String toString() => 'This account may not preview placement here.';
}

/// A host or sandbox a Station reaches through a transport (`local`, `ssh` or another
/// provider), with what that transport can do there.
class TheaterSummary {
  const TheaterSummary({
    required this.id,
    required this.access,
    this.host,
    this.provider,
    this.labels = const {},
    this.capabilities,
    this.agents = 'auto',
    this.egress = 'direct',
    this.harnesses = const [],
    this.unavailable,
    this.weakened = const [],
    this.settingsStatus = const [],
    this.requires,
    this.report,
    this.madeFor,
    this.resources,
    this.runs = 0,
  });

  final String id;
  final String access;
  final String? host;
  final String? provider;
  final Map<String, String> labels;
  final TheaterCapabilities? capabilities;

  /// Where the harness may run: `auto`, `local` or `remote-hands`.
  final String agents;

  /// How the Theater reaches the provider's API: `direct`, `proxy`, `station` or `none`.
  final String egress;
  final List<String> harnesses;

  /// Why the Station cannot reach the Theater now, when it cannot.
  final String? unavailable;

  /// Settings looser than their defaults, and credentials found on the Theater outside
  /// AI6's leases.
  final List<String> weakened;
  final List<SettingsNotice> settingsStatus;

  List<SettingsNotice> get notices => settingsStatus.isNotEmpty
      ? settingsStatus
      : weakened.map(SettingsNotice.legacyTheater).toList(growable: false);

  /// What the Theater must have before Runs run there.
  final TheaterRequirements? requires;

  /// What the Station's last probe found there.
  final TheaterReport? report;

  /// The Mission an ephemeral Theater was made for.
  final String? madeFor;

  /// Its CPUs, load and memory as last sampled; `null` until a sample succeeds.
  final HostResources? resources;

  /// Runs the Station is running there.
  final int runs;

  /// The Theater declares requirements that are unchecked or unmet.
  bool get unfit => requires != null && (report == null || !report!.fit);

  factory TheaterSummary.fromWire(WireStationBoardStationsTheaters wire) =>
      TheaterSummary(
        id: wire.id,
        access: wire.access,
        host: wire.host,
        provider: wire.provider,
        labels: wire.labels,
        capabilities: switch (wire.capabilities) {
          final capabilities? => TheaterCapabilities.fromWire(capabilities),
          _ => null,
        },
        agents: wire.agents ?? 'auto',
        egress: wire.egress ?? 'direct',
        harnesses: wire.harnesses,
        unavailable: wire.unavailable,
        weakened: wire.weakened,
        settingsStatus: [
          for (final notice in wire.settingsStatus)
            ?SettingsNotice.classified(notice.classValue, notice.text),
        ],
        requires: switch (wire.requires) {
          final requires? => TheaterRequirements.fromWire(requires),
          _ => null,
        },
        report: switch (wire.report) {
          final report? => TheaterReport.fromWire(report),
          _ => null,
        },
        madeFor: wire.madeFor,
        resources: switch (wire.resources) {
          final resources? => HostResources.fromWire(resources),
          _ => null,
        },
        runs: wire.runs ?? 0,
      );

  String get description {
    final via = provider ?? host;
    final where = via == null ? access : '$access $via';
    final tags = labels.entries.map((e) => '${e.key}=${e.value}').join(', ');
    return [
      tags.isEmpty ? where : '$where · $tags',
      if (access == 'ephemeral') 'a fresh Theater is made for each Mission',
      if (madeFor != null) 'made for Mission $madeFor',
      if (unavailable != null) 'unreachable: $unavailable',
      resources?.description ?? 'resources unknown',
      if (runs > 0) '$runs running',
      if (capabilities != null) capabilities!.description,
      ...?capabilities?.notes,
      'agents $agents · egress $egress',
      if (harnesses.isNotEmpty) 'harnesses ${harnesses.join(', ')}',
      if (requires != null) 'requires ${requires!.description}',
      if (requires != null && report == null) 'requirements not checked yet',
      ...?report?.lines,
    ].join('\n');
  }
}

/// What a Theater must have before Runs run there.
class TheaterRequirements {
  const TheaterRequirements({
    this.os,
    this.harnesses = const [],
    this.tools = const [],
    this.diskMb,
  });

  final String? os;
  final List<String> harnesses;
  final List<String> tools;
  final int? diskMb;

  factory TheaterRequirements.fromWire(
    WireStationBoardStationsTheatersRequires wire,
  ) => TheaterRequirements(
    os: wire.os,
    harnesses: wire.harnesses,
    tools: wire.tools,
    diskMb: wire.diskMb,
  );

  String get description => [
    ?os,
    ...harnesses,
    ...tools,
    if (diskMb != null) '$diskMb MiB free',
  ].join(', ');
}

/// What a Station's probe found on a Theater.
class TheaterReport {
  const TheaterReport({
    this.found = const {},
    this.freeMb,
    this.unmet = const [],
    this.error,
  });

  /// Programs found, with the first line each printed for `--version`.
  final Map<String, String> found;
  final int? freeMb;

  /// Each unmet requirement as `requirement: reason`.
  final List<String> unmet;

  /// Why the probe could not finish.
  final String? error;

  bool get fit => error == null && unmet.isEmpty;

  factory TheaterReport.fromWire(WireStationBoardStationsTheatersReport wire) =>
      TheaterReport(
        found: wire.found,
        freeMb: wire.freeMb,
        unmet: [
          for (final unmet in wire.unmet)
            '${unmet.requirement}: ${unmet.reason}',
        ],
        error: wire.error,
      );

  List<String> get lines => [
    if (error != null) 'not checked: $error',
    ...unmet.map((unmet) => 'unmet: $unmet'),
    if (found.isNotEmpty)
      'found ${found.entries.map((e) => '${e.key} ${e.value}'.trim()).join(', ')}',
    if (freeMb != null) '$freeMb MiB free',
  ];
}

class PlacementChoice {
  const PlacementChoice({
    required this.station,
    required this.theater,
    required this.agent,
    required this.mode,
    required this.score,
  });

  final String station;
  final String theater;
  final String agent;

  /// `field` runs the harness on the Theater; `remote-hands` runs it on the Station and
  /// acts on the Theater through the transport.
  final String mode;

  /// How loaded the Station and Theater are, 0 (idle) to 4; `spread` prefers the lowest,
  /// `pack` the highest.
  final double score;

  factory PlacementChoice.fromJson(Map<String, dynamic> json) =>
      PlacementChoice(
        station: json['station'] as String,
        theater: json['theater'] as String,
        agent: json['agent'] as String,
        mode: json['mode'] as String,
        score: (json['score'] as num).toDouble(),
      );

  String get description =>
      '$station \u00b7 $theater \u00b7 $agent'
      '${mode == 'field' ? '' : ' \u00b7 $mode'}'
      ' \u00b7 score ${score.toStringAsFixed(2)}';
}

class PlacementRejection {
  const PlacementRejection({
    required this.reason,
    this.station,
    this.theater,
    this.agent,
  });

  final String? station;
  final String? theater;
  final String? agent;
  final String reason;

  factory PlacementRejection.fromJson(Map<String, dynamic> json) =>
      PlacementRejection(
        station: json['station'] as String?,
        theater: json['theater'] as String?,
        agent: json['agent'] as String?,
        reason: json['reason'] as String,
      );

  /// What was ruled out: the Station and Theater it names, then the Agent.
  String get subject => [
    station,
    theater,
    if (agent != null) 'Agent $agent',
  ].whereType<String>().join(' / ');
}

/// Where a Mission for an Operation would run and why each other place would not.
class PlacementPreview {
  const PlacementPreview({
    required this.operationId,
    required this.policyStation,
    required this.choices,
    required this.rejections,
  });

  final String operationId;
  final String policyStation;
  final List<PlacementChoice> choices;
  final List<PlacementRejection> rejections;

  factory PlacementPreview.fromJson(Map<String, dynamic> json) =>
      PlacementPreview(
        operationId: json['operation_id'] as String,
        policyStation: json['policy_station'] as String,
        choices: (json['choices'] as List<dynamic>)
            .map((c) => PlacementChoice.fromJson(c as Map<String, dynamic>))
            .toList(growable: false),
        rejections: (json['rejections'] as List<dynamic>)
            .map((r) => PlacementRejection.fromJson(r as Map<String, dynamic>))
            .toList(growable: false),
      );
}

class UserSessionSummary {
  const UserSessionSummary({
    required this.personId,
    required this.name,
    required this.displayName,
    required this.groups,
    required this.expiresAt,
    required this.operations,
    this.initials,
    this.stations = const [],
    this.roster = const [],
    this.config = const {},
    this.globalActions = const [],
    this.reports = const [],
    this.moneypenny = false,
  });

  final String personId;
  final String name;
  final String? displayName;

  /// The avatar's letters when the directory gave a given name and surname (the gateway
  /// sends them then); otherwise the app derives them from the name.
  final String? initials;
  final List<String> groups;
  final double expiresAt;
  final List<UserOperationAccess> operations;
  final List<UserStationAccess> stations;

  /// The person's actions on the roster every Station reads (`roster.read`, `roster.manage`).
  final List<String> roster;

  /// The person's actions on each configuration family the Roster page edits beyond the
  /// roster (`config.read`, `config.manage`), by route kind; a family with none is absent.
  final Map<String, List<String>> config;

  /// The person's actions on the global access policy and the accounts.
  final List<String> globalActions;

  /// The person's actions on M's own Reports (`station.read` reads them, `station.configure`
  /// assesses them).
  final List<String> reports;

  /// Whether this gateway serves Moneypenny; the app offers her only when it does.
  final bool moneypenny;

  factory UserSessionSummary.fromJson(Map<String, dynamic> json) =>
      UserSessionSummary(
        personId: json['person_id'] as String,
        name: json['name'] as String,
        displayName: json['display_name'] as String?,
        initials: json['initials'] as String?,
        groups: (json['groups'] as List<dynamic>).cast<String>(),
        expiresAt: (json['expires_at'] as num).toDouble(),
        operations: (json['operations'] as List<dynamic>)
            .map(
              (operation) => UserOperationAccess.fromJson(
                operation as Map<String, dynamic>,
              ),
            )
            .toList(growable: false),
        stations: (json['stations'] as List<dynamic>? ?? const [])
            .map(
              (station) =>
                  UserStationAccess.fromJson(station as Map<String, dynamic>),
            )
            .toList(growable: false),
        roster: (json['roster'] as List<dynamic>? ?? const []).cast<String>(),
        config: {
          for (final MapEntry(:key, :value)
              in (json['config'] as Map<String, dynamic>? ?? const {}).entries)
            key: (value as List<dynamic>).cast<String>(),
        },
        reports: (json['reports'] as List<dynamic>? ?? const []).cast<String>(),
        globalActions: (json['global_actions'] as List<dynamic>? ?? const [])
            .cast<String>(),
        moneypenny: json['moneypenny'] as bool? ?? false,
      );
}

class UserOperationAccess {
  const UserOperationAccess({
    required this.operationId,
    required this.actions,
    this.name,
    this.parent,
    this.compartments = const [],
  });

  final String operationId;

  /// What the Operation is called; `null` when it has no name.
  final String? name;
  final List<String> actions;

  /// The nearest Operation above it the person may read; `null` for a root, or when every
  /// ancestor is hidden from the person.
  final String? parent;

  /// The compartments that give the person something here.
  final List<String> compartments;

  factory UserOperationAccess.fromJson(Map<String, dynamic> json) =>
      UserOperationAccess(
        operationId: json['operation_id'] as String,
        actions: (json['actions'] as List<dynamic>).cast<String>(),
        name: json['name'] as String?,
        parent: json['parent'] as String?,
        compartments: (json['compartments'] as List<dynamic>? ?? const [])
            .cast<String>(),
      );
}

class UserStationAccess {
  const UserStationAccess({required this.stationId, required this.actions});

  final String stationId;
  final List<String> actions;

  factory UserStationAccess.fromJson(Map<String, dynamic> json) =>
      UserStationAccess(
        stationId: json['station_id'] as String,
        actions: (json['actions'] as List<dynamic>).cast<String>(),
      );
}

class StationSettingsSummary {
  const StationSettingsSummary({
    required this.stationId,
    required this.maxConcurrentMissions,
    required this.configured,
    required this.executionEnabled,
    this.minFreeMemoryMb = defaultMinFreeMemoryMb,
    this.maxCpuPercent = defaultMaxCpuPercent,
  });

  /// The Station's defaults when nothing was set: below 512 MiB free or above 95% CPU it
  /// takes no new Missions.
  static const defaultMinFreeMemoryMb = 512;
  static const defaultMaxCpuPercent = 95;

  final String stationId;
  final int maxConcurrentMissions;
  final bool configured;
  final bool executionEnabled;

  /// Free memory in MiB below which the Station takes no new Missions; 0 turns it off.
  final int minFreeMemoryMb;

  /// CPU percent above which the Station takes no new Missions; 100 turns it off.
  final int maxCpuPercent;

  factory StationSettingsSummary.fromJson(Map<String, dynamic> json) =>
      StationSettingsSummary(
        stationId: json['station_id'] as String,
        maxConcurrentMissions: json['max_concurrent_missions'] as int,
        configured: json['configured'] as bool,
        executionEnabled: json['execution_enabled'] as bool,
        minFreeMemoryMb:
            json['min_free_memory_mb'] as int? ?? defaultMinFreeMemoryMb,
        maxCpuPercent: json['max_cpu_percent'] as int? ?? defaultMaxCpuPercent,
      );
}

class MissionProposalSummary {
  const MissionProposalSummary({
    required this.id,
    required this.operationId,
    required this.parentMissionId,
    required this.proposerAgentId,
    required this.proposerRunId,
    required this.title,
    required this.body,
    required this.role,
    required this.tags,
    required this.priority,
    required this.createdAt,
    this.vetting,
  });

  final String id;
  final String operationId;
  final String parentMissionId;
  final String proposerAgentId;
  final String proposerRunId;
  final String title;
  final String body;
  final String? role;
  final List<String> tags;
  final int priority;
  final double createdAt;

  /// What M's vetting found: `null` until it has looked, empty when the proposal is clean.
  final List<VettingFinding>? vetting;

  factory MissionProposalSummary.fromJson(Map<String, dynamic> json) {
    final brief = json['brief'] as Map<String, dynamic>;
    return MissionProposalSummary(
      id: json['id'] as String,
      operationId: json['operation_id'] as String,
      parentMissionId: json['parent_mission_id'] as String,
      proposerAgentId: json['proposer_agent_id'] as String,
      proposerRunId: json['proposer_run_id'] as String,
      title: brief['title'] as String,
      body: brief['body'] as String? ?? '',
      role: brief['role'] as String?,
      tags: (brief['tags'] as List<dynamic>? ?? const []).cast<String>(),
      priority: brief['priority'] as int? ?? 0,
      createdAt: (json['created_at'] as num).toDouble(),
      vetting: json['vetting'] == null
          ? null
          : vettingFindings(json['vetting'] as Map<String, dynamic>),
    );
  }
}

class AgentRoleSummary {
  const AgentRoleSummary({
    required this.id,
    required this.purpose,
    required this.policy,
    this.operationOverride = false,
    this._fields = const {},
  });

  final String id;
  final String purpose;
  final String policy;
  final bool operationOverride;
  final Map<String, Object?> _fields;

  factory AgentRoleSummary.fromJson(Map<String, dynamic> json) =>
      AgentRoleSummary(
        id: json['id'] as String,
        purpose: json['purpose'] as String,
        policy: json['policy'] as String,
        operationOverride: json['operation_override'] as bool? ?? false,
        fields: {...json}..remove('operation_override'),
      );

  Map<String, Object?> toJson() => {
    ..._fields,
    'id': id,
    'purpose': purpose,
    'policy': policy,
  };
}

class _DesktopWindowHost extends StatefulWidget {
  const _DesktopWindowHost({required this.board, required this.chatSettings});

  final MissionBoard board;
  final ChatSettings chatSettings;

  @override
  State<_DesktopWindowHost> createState() => _DesktopWindowHostState();
}

class _DesktopWindowHostState extends State<_DesktopWindowHost> {
  late final WindowController _mainWindow;

  @override
  void initState() {
    super.initState();
    _mainWindow = WindowController(
      size: const Size(1280, 820),
      title: 'Outer Office | AI6',
      delegate: _MainWindowDelegate(),
    );
  }

  @override
  void dispose() {
    _mainWindow.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => WindowManager(
    initialWindows: [
      WindowEntry(
        controller: _mainWindow,
        builder: (_) => OuterOfficeApp(
          board: widget.board,
          desktopWindows: true,
          chatSettings: widget.chatSettings,
        ),
      ),
    ],
  );
}

class _MainWindowDelegate with WindowControllerDelegate {
  @override
  void onWindowDestroyed() {
    super.onWindowDestroyed();
    ServicesBinding.instance.exitApplication(AppExitType.required);
  }
}

@immutable
class RunSummary {
  const RunSummary({
    required this.operationId,
    required this.missionId,
    required this.runId,
    required this.state,
    required this.sequence,
    this.reason,
    this.updatedAt,
    this.exposure = const [],
    this.stationId,
    this.agent,
  });

  final String operationId;
  final String missionId;
  final String runId;
  final String? state;

  /// Why AI6 holds the Run in its state: `green-ink` while a step waits for a person's
  /// approval, `budget` after a spending limit.
  final String? reason;
  final int sequence;

  /// When the gateway last received this Run's state, as Unix seconds; the most
  /// recently updated Run of a Mission carries the Mission's current state.
  final double? updatedAt;

  /// The untrusted input the Run has read (`brief:source`, `tool:WebFetch`, ...).
  final List<String> exposure;

  /// The Station that holds, or last held, the Run; `null` when the gateway has no
  /// record of it.
  final String? stationId;

  /// The Agent its Mission's brief names; `null` before the brief arrives.
  final String? agent;

  /// A new state replaces the reason with [reason]; without one the reason stays.
  RunSummary copyWith({String? state, int? sequence, String? reason}) =>
      RunSummary(
        operationId: operationId,
        missionId: missionId,
        runId: runId,
        state: state ?? this.state,
        reason: state == null ? this.reason : reason,
        sequence: sequence ?? this.sequence,
        updatedAt: state == null
            ? updatedAt
            : DateTime.now().millisecondsSinceEpoch / 1000,
        exposure: exposure,
        stationId: stationId,
        agent: agent,
      );

  factory RunSummary.fromJson(Map<String, dynamic> json) =>
      RunSummary.fromWire(WireBoardRun.fromJson(json));

  /// A Run as the gateway's generated model says it.
  factory RunSummary.fromWire(WireBoardRun wire) => RunSummary(
    operationId: wire.operationId,
    missionId: wire.missionId,
    runId: wire.runId,
    state: wire.state,
    reason: wire.reason,
    sequence: wire.sequence,
    updatedAt: wire.updatedAt,
    exposure: wire.exposure,
    stationId: wire.stationId,
    agent: wire.agent,
  );
}

class MissionBriefSummary {
  const MissionBriefSummary({
    required this.operationId,
    required this.missionId,
    this.handle,
    required this.prompt,
    this.name,
    required this.agentId,
    required this.roleId,
    required this.handlerProvider,
    required this.terminalProvider,
    required this.workingDirectory,
    required this.model,
    required this.effort,
    required this.environmentKeys,
    this.stationId,
    this.theaterId,
    this.mode,
    this.origin,
  });

  final String operationId;
  final String missionId;

  /// What the Mission was called when the board was read.
  final String? handle;
  final String prompt;

  /// What to show beside the Mission ID: a person's title, or an issue's title. An issue's is
  /// written by whoever can open one, so it is shown as text and nothing acts on it.
  final String? name;

  /// The issue a brief from a Source came from, as `TRACKER:ITEM`.
  String? get sourceIssue =>
      origin?.origin == 'source' && origin?.reference != null
      ? '${origin?.principal ?? 'source'}:${origin!.reference}'
      : null;

  /// Where the brief came from, as the Station recorded it; `null` for a Mission started
  /// directly on a Station.
  final BriefOrigin? origin;
  final String? agentId;
  final String? roleId;
  final String handlerProvider;
  final String terminalProvider;
  final String workingDirectory;
  final String? model;
  final String? effort;
  final List<String> environmentKeys;
  final String? stationId;
  final String? theaterId;

  /// `field` when the harness runs on the Theater, `remote-hands` when it runs on the
  /// Station and acts on the Theater through its transport.
  final String? mode;

  static MissionBriefSummary? fromMissionJson(Map<String, dynamic> json) =>
      fromWire(WireBoardMission.fromJson(json));

  static MissionBriefSummary? fromWire(WireBoardMission mission) {
    final brief = mission.brief;
    if (brief == null) return null;
    return MissionBriefSummary(
      operationId: mission.operationId,
      missionId: mission.missionId,
      handle: mission.handle,
      prompt: brief.prompt,
      name: brief.name,
      agentId: brief.agentId,
      roleId: brief.roleId,
      handlerProvider: brief.handlerProvider,
      terminalProvider: brief.terminalProvider,
      workingDirectory: brief.workingDirectory,
      model: brief.model,
      effort: brief.effort,
      environmentKeys: brief.environmentKeys,
      stationId: brief.stationId,
      theaterId: brief.theaterId,
      mode: brief.mode,
      origin: switch (brief.provenance) {
        final provenance? => BriefOrigin.fromWire(provenance),
        _ => null,
      },
    );
  }
}

/// Who asked for a Mission: the provenance AI6 recorded where its brief entered.
class BriefOrigin {
  const BriefOrigin({
    required this.origin,
    required this.receivedBy,
    this.principal,
    this.reference,
    this.itemUrl,
  });

  /// `operator`, `source`, `sleeper`, `proposal`, `review` or `registry_drop`.
  final String origin;

  /// The Station, or `universal-exports`, that accepted the brief.
  final String receivedBy;

  /// The person, Source provider, Sleeper or proposing Agent; `null` for a registry drop.
  final String? principal;

  /// The Source item, Sleeper fingerprint or proposing Run.
  final String? reference;
  final String? itemUrl;

  /// A brief nobody AI6 authenticated put into the queue.
  bool get isRegistryDrop => origin == 'registry_drop';

  factory BriefOrigin.fromJson(Map<String, dynamic> json) =>
      BriefOrigin.fromWire(WireBoardMissionBriefProvenance.fromJson(json));

  factory BriefOrigin.fromWire(WireBoardMissionBriefProvenance wire) =>
      BriefOrigin(
        origin: wire.origin,
        receivedBy: wire.receivedBy,
        principal: wire.principal,
        reference: wire.reference,
        itemUrl: wire.itemUrl,
      );

  /// One line for the Mission detail.
  String describe() => switch (origin) {
    'operator' => 'Operator ${principal ?? 'unknown'} via $receivedBy',
    'source' =>
      'Source ${principal ?? 'unknown'} item ${reference ?? 'unknown'}',
    'sleeper' => 'Sleeper ${principal ?? 'unknown'}, fired by $receivedBy',
    'proposal' =>
      'Proposal by Agent ${principal ?? 'unknown'}, approved via $receivedBy',
    'review' => 'Chief of Staff review queued by $receivedBy',
    'registry_drop' =>
      'Dropped into the Registry queue (unauthenticated), found by $receivedBy',
    _ => '$origin via $receivedBy',
  };
}

/// The words a person reads for a verdict's wire spelling.
String verdictWords(String verdict) => switch (verdict) {
  'confirmed' => 'Confirmed',
  'disputed' => 'Disputed',
  'failed-verification' => 'Failed verification',
  _ => verdict,
};

/// What a person found when they checked how a run ended.
class RunVerdictSummary {
  const RunVerdictSummary({required this.verdict, required this.by, this.note});

  /// `confirmed`, `disputed` or `failed-verification`.
  final String verdict;
  final String by;
  final String? note;

  factory RunVerdictSummary.fromWire(WireBoardMissionHistoryVerdict wire) =>
      RunVerdictSummary(verdict: wire.verdict, by: wire.by, note: wire.note);

  /// `Disputed, by PERSON: the tag was never pushed`.
  String describe() =>
      '${verdictWords(verdict)}, by $by${note == null ? '' : ': $note'}';
}

/// One start of a Run: what ran, where, from which history and with what prompt.
class RunStartSummary {
  const RunStartSummary({
    required this.handler,
    required this.station,
    required this.history,
    required this.promptChars,
    required this.excerpt,
  });

  final String handler;
  final String station;

  /// `fresh`, `resumed PROVIDER_ID` or `hand-off RUN`.
  final String history;
  final int promptChars;

  /// The first characters of the prompt, as data.
  final String excerpt;

  factory RunStartSummary.fromWire(WireBoardMissionHistoryStarts wire) =>
      RunStartSummary(
        handler: wire.handler,
        station: wire.station,
        history: switch (wire.history) {
          WireBoardMissionHistoryStartsHistory(resumed: final resumed?) =>
            'resumed ${resumed.providerId}',
          WireBoardMissionHistoryStartsHistory(handOff: final handOff?) =>
            'hand-off ${handOff.run}',
          _ => 'fresh',
        },
        promptChars: wire.prompt.chars,
        excerpt: wire.prompt.excerpt,
      );

  /// `claude on station-alpha, resumed provider-id-7: "carry on" (8 characters)`.
  String describe() =>
      '$handler on $station, $history: "$excerpt" ($promptChars characters)';
}

/// What one probe found of one deliverable.
class ProbeEvidenceSummary {
  const ProbeEvidenceSummary({
    required this.deliverable,
    required this.result,
    required this.detail,
    required this.at,
  });

  /// `kind` or `kind:target`.
  final String deliverable;

  /// `found`, `missing`, `unprobed` or `failed`.
  final String result;

  /// What was read, in a line; it may quote a tracker or a server, so it is data.
  final String detail;

  /// When the probe ran, as Unix seconds.
  final double at;

  factory ProbeEvidenceSummary.fromWire(WireBoardMissionHistoryEvidence wire) =>
      ProbeEvidenceSummary(
        deliverable: wire.deliverable,
        result: wire.result,
        detail: wire.detail,
        at: wire.at,
      );
}

/// Where a Mission with no Run stands, as the gateway read it from the Registry.
class PendingMission {
  const PendingMission({
    required this.state,
    required this.kind,
    this.reason,
    this.failures = 0,
    this.retryAt,
    this.agent,
    this.station,
    this.name,
    this.at,
  });

  /// `queued` or `failed`.
  final String state;

  /// `unplaced`, `waiting`, `retrying`, `recovering`, `queued` or `failed`.
  final String kind;

  /// Why it waits, why its last start failed, or why it failed. Text of a Station or an
  /// Agent's setup, shown as it is.
  final String? reason;

  /// Start tries that failed in a row.
  final int failures;

  /// When the next try is due, as Unix seconds, while it waits out a backoff.
  final double? retryAt;
  final String? agent;

  /// The Station that holds it; `null` for a brief no Station has taken.
  final String? station;

  /// What to show beside its handle.
  final String? name;

  /// When the Registry last said so, as Unix seconds.
  final double? at;

  factory PendingMission.fromJson(Map<String, dynamic> json) =>
      PendingMission.fromWire(WireBoardMissionPending.fromJson(json));

  /// Where a Mission with no Run stands, as the gateway's generated model says it.
  factory PendingMission.fromWire(WireBoardMissionPending wire) =>
      PendingMission(
        state: wire.state,
        kind: wire.kind,
        reason: wire.reason,
        failures: wire.failures,
        retryAt: wire.retryAt,
        agent: wire.agent,
        station: wire.station,
        name: wire.name,
        at: wire.at,
      );

  /// What it is doing, in words, at [now] (Unix seconds): `Retrying: 3 starts failed, next try
  /// in 160 s`.
  String describe(double now) => switch (kind) {
    'unplaced' => 'Waiting for a Station to take it',
    'waiting' => 'Waiting: it has not started',
    'retrying' =>
      'Retrying: $failures ${failures == 1 ? 'start' : 'starts'} failed'
          '${_next(now)}',
    'recovering' => 'Waiting to be resumed after a restart',
    'failed' => 'Failed before it started',
    'filed' => name ?? stateLine(state, reason),
    _ => 'Queued',
  };

  String _next(double now) {
    final at = retryAt;
    if (at == null) return '';
    return at > now
        ? ', next try in ${(at - now).round()} s'
        : ', next try due';
  }
}

/// One run at a Mission: where it ran and how it stands.
class MissionRunSummary {
  const MissionRunSummary({
    required this.number,
    required this.station,
    required this.status,
    this.deliverables = const [],
    this.evidence = const [],
    this.probeRequested,
    this.runId,
    this.handle,
    this.theater,
    this.lost,
    this.checkpointBranch,
    this.route,
    this.verdict,
    this.finalReport,
    this.starts = const [],
    this.state,
    this.changes,
  });

  final int number;

  /// How its Mission stood at the run's last write, when recorded.
  final String? state;

  /// How many changes its safe house reported: 0 made none, null reported nothing.
  final int? changes;

  /// AI6's ID for this run, its UID, apart from the provider's Run ID.
  final String? runId;

  /// The run's handle, `<mission handle>.<run>`, as the Mission was called when it opened.
  final String? handle;
  final String station;
  final String? theater;

  /// `active`, `parked`, `ended` or `lost`.
  final String status;

  /// Why the run was lost, when it was.
  final String? lost;

  /// The branch its work was last checkpointed to, when it was.
  final String? checkpointBranch;

  /// The handler, model and pool it ran on, once it was launched.
  final String? route;

  /// What a person found when they checked how it ended.
  final RunVerdictSummary? verdict;

  /// The last message its Agent ended a turn with, as data; only one Mission's detail has it.
  final String? finalReport;

  /// What the Mission was to deliver, as `kind` or `kind:target`, once it went verifying.
  final List<String> deliverables;

  /// What the Station's probes found of those, oldest first.
  final List<ProbeEvidenceSummary> evidence;

  /// When a probe was asked for, as Unix seconds, until the Station has run it.
  final double? probeRequested;

  /// Every start of the run, oldest first.
  final List<RunStartSummary> starts;

  /// `handler model (pool name)`, from what a Run record says of its route.
  static String? _routeOf(WireBoardMissionHistoryRoute? route) {
    if (route == null) return null;
    return [
      route.handler,
      if (route.model case final String model) model,
      if (route.pool case final String pool) '(pool $pool)',
    ].join(' ');
  }

  factory MissionRunSummary.fromJson(Map<String, dynamic> json) =>
      MissionRunSummary.fromWire(WireBoardMissionHistory.fromJson(json));

  factory MissionRunSummary.fromWire(WireBoardMissionHistory wire) =>
      MissionRunSummary(
        number: wire.number,
        runId: wire.runId,
        handle: wire.handle,
        station: wire.station,
        status: wire.status,
        theater: wire.theater,
        lost: wire.lost,
        checkpointBranch: wire.checkpointBranch,
        route: _routeOf(wire.route),
        verdict: switch (wire.verdict) {
          final verdict? => RunVerdictSummary.fromWire(verdict),
          _ => null,
        },
        finalReport: wire.finalReport,
        state: wire.state,
        changes: wire.changes,
        deliverables: wire.deliverables,
        evidence: wire.evidence
            .map(ProbeEvidenceSummary.fromWire)
            .toList(growable: false),
        probeRequested: wire.probeRequested,
        starts: wire.starts
            .map(RunStartSummary.fromWire)
            .toList(growable: false),
      );

  /// What the run produced, in words: never "succeeded", and "no result recorded" is not
  /// "no changes made".
  String get changesLabel => switch (changes) {
    null => 'no result recorded',
    0 => 'no changes made',
    1 => '1 file changed',
    final count => '$count files changed',
  };

  /// How the run ended: a `done` says whether a person checked it.
  String? get outcomeLabel => switch (state) {
    null => null,
    'done' =>
      verdict?.verdict == 'confirmed'
          ? 'done (verified)'
          : 'done (not verified)',
    final other => other,
  };

  String describe() => [
    'Run $number',
    status,
    'Station $station',
    if (theater case final theater?) 'Theater $theater',
  ].join(' · ');
}

/// The app: its pages are routes ([OoRoute]), read from and written to the web URL after the
/// `#` (`#/missions?state=failed`).
class OuterOfficeApp extends StatefulWidget {
  const OuterOfficeApp({
    required this.board,
    required this.desktopWindows,
    this.chatSettings = const ChatSettings(),
    super.key,
  });

  final MissionBoard board;
  final bool desktopWindows;

  /// Moneypenny's chat sizes and timing, `ai6.cfg`'s `[oo.chat]`.
  final ChatSettings chatSettings;

  @override
  State<OuterOfficeApp> createState() => _OuterOfficeAppState();
}

class _OuterOfficeAppState extends State<OuterOfficeApp>
    with WidgetsBindingObserver {
  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
  }

  // On the web these follow the page's visibility: a tab in the background is `hidden`, and a
  // window merely behind another stays `inactive`, still shown.
  @override
  void didChangeAppLifecycleState(AppLifecycleState state) =>
      widget.board.setVisible(switch (state) {
        AppLifecycleState.resumed || AppLifecycleState.inactive => true,
        _ => false,
      });

  late final OoRouterDelegate _router = OoRouterDelegate(
    shell: (context, router) => _AccessGate(
      board: widget.board,
      desktopWindows: widget.desktopWindows,
      chatSettings: widget.chatSettings,
      router: router,
    ),
    pages: (context, pageId) =>
        widget.board.accessToken == null || widget.board.demo
        ? null
        : HerPagesPage(actions: widget.board, focus: pageId),
  );
  final _location = PlatformRouteInformationProvider(
    initialRouteInformation: RouteInformation(
      uri: Uri.parse(
        WidgetsBinding.instance.platformDispatcher.defaultRouteName,
      ),
    ),
  );
  late final RouterConfig<OoRoute> _config = RouterConfig(
    routeInformationProvider: _location,
    routeInformationParser: OoRouteParser(onUnknown: _router.unknown),
    routerDelegate: _router,
    backButtonDispatcher: RootBackButtonDispatcher(),
  );

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _router.dispose();
    _location.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AnimatedBuilder(
    animation: widget.board,
    builder: (context, _) => OoMaterialApp(
      themeId: widget.board.themeId,
      backdrop: widget.board.backdrop,
      title: 'Outer Office | AI6',
      routerConfig: _config,
      around: (child) => StaySignedIn(board: widget.board, child: child),
    ),
  );
}

class _AccessGate extends StatefulWidget {
  const _AccessGate({
    required this.board,
    required this.desktopWindows,
    required this.chatSettings,
    required this.router,
  });

  final MissionBoard board;
  final bool desktopWindows;
  final ChatSettings chatSettings;
  final OoRouterDelegate router;

  @override
  State<_AccessGate> createState() => _AccessGateState();
}

class _AccessGateState extends State<_AccessGate> {
  MoneypennyChat? _chat;

  @override
  void dispose() {
    _drop();
    super.dispose();
  }

  /// The conversation with Moneypenny for the signed-in token: made once the profile says this
  /// gateway serves her, replaced when the token changes, gone at sign-out. The preview gets
  /// the scripted sample conversation, which reaches no network, and nothing else does.
  MoneypennyChat? _chatFor(MissionBoard board) {
    final token = board.demo ? 'demo' : board.accessToken;
    if (token == null || !board.moneypennyServed) {
      _drop();
      return null;
    }
    if (_chat case final chat? when chat.controller.token == token) return chat;
    _drop();
    final popups = widget.desktopWindows ? null : browserPopups();
    final chat = _chat = moneypennyChatFor(
      board,
      board.webChatSettings ?? widget.chatSettings,
      openWindow: widget.desktopWindows
          ? (context, chat, onClosed) =>
                _openChatWindow(context, chat, onClosed, board)
          : popups == null
          ? null
          : popupChatWindowOpener(
              popups,
              appearance: board,
              appearanceNow: () => {
                'theme': board.themeId,
                'backdrop': board.backdrop,
              },
              onActivity: board.markActive,
              renewals: board.renewals,
            ),
      windowOutlivesPage: widget.desktopWindows,
    );
    // Connected from sign-in, not from the first time the chat is shown, so the stored
    // conversation resumes and the socket outlives the page that is showing.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (identical(_chat, chat)) chat.controller.open();
    });
    return chat;
  }

  /// Disposes the old conversation after this frame, once nothing shows it.
  void _drop() {
    final chat = _chat;
    if (chat == null) return;
    _chat = null;
    WidgetsBinding.instance.addPostFrameCallback((_) => chat.dispose());
  }

  @override
  Widget build(BuildContext context) => AnimatedBuilder(
    animation: widget.board,
    builder: (context, _) {
      final board = widget.board;
      final chat = _chatFor(board);
      if (!board.demo && board.accessToken == null) {
        return board.resuming
            ? const Scaffold(body: Center(child: CircularProgressIndicator()))
            : SignInPage(board: board);
      }
      return MissionBoardPage(
        board: board,
        desktopWindows: widget.desktopWindows,
        chat: chat,
        route: widget.router.page,
        onRoute: (route) => widget.router.go(context, route),
        onFollow: (route) => widget.router.follow(context, route),
        openedByMoneypenny: widget.router.openedByMoneypenny,
        notice: widget.router.notice,
        onDismissNotice: widget.router.dismissNotice,
      );
    },
  );
}

/// The person's conversation with Moneypenny on [board]'s sign-in. The app remembers the
/// layout and the last conversation in the browser's or the device's storage; a pop-out is
/// given [conversation] instead and remembers nothing.
MoneypennyChat moneypennyChatFor(
  MissionBoard board,
  ChatSettings settings, {
  ChatWindowOpener? openWindow,
  bool windowOutlivesPage = true,
  Future<String?>? conversation,
  bool remember = true,
}) {
  final preferences = remember
      ? ChatPreferences(SharedPreferences.getInstance())
      : null;
  // The preview's sample conversation is nobody's to go back to.
  final person = board.demo ? null : board.userSession?.personId;
  // The agents a provider offers and the ones added by hand: none in the preview.
  final providers = board.demo
      ? null
      : ProviderChats(
          AgentSources.platform(
            tokens: board,
            settings: board.limits.agents,
            person: person,
          ),
        );
  return MoneypennyChat(
    controller: AssistantController(
      providers: providers,
      token: board.demo ? 'demo' : board.accessToken!,
      connect: board.demo
          ? DemoAssistantChannel.new
          : board.assistantChannel ??
                () => connectAssistant(
                  board.apiOrigin,
                  links: board.browserLinks,
                ),
      connectTimeout: settings.connectTimeout,
      retryDelay: settings.retryDelay,
      retryMaxDelay: settings.retryMaxDelay,
      lastConversation:
          conversation ??
          (person == null ? null : preferences?.readConversation(person)),
      onConversation: person == null || preferences == null
          ? null
          : (id) => unawaited(
              preferences
                  .writeConversation(person, id)
                  .catchError((Object _) {}),
            ),
    ),
    label: board.demo ? demoConversationLabel : null,
    preferences: preferences,
    settings: settings,
    proposalWait: board.limits.controls.confirming,
    pageActions: board.demo ? null : board,
    missions: board.demo ? null : board,
    transcripts: board.demo ? null : board,
    imageInput: board.demo ? null : platformImageInput(),
    imageLoader: board.demo ? null : board.conversationImage,
    commands: board.demo ? const DemoCommands() : board,
    talk: board.demo ? null : BoardTalk(board),
    ownAgents: OwnAgentLinks(board, providers: providers),
    openWindow: openWindow,
    windowOutlivesPage: windowOutlivesPage,
  );
}

/// Moneypenny's own window, themed like the app.
AppWindow _openChatWindow(
  BuildContext context,
  MoneypennyChat chat,
  VoidCallback onClosed,
  MissionBoard board,
) => openChatWindow(
  context,
  chat: chat,
  onClosed: onClosed,
  app: (home) => boardThemedApp(board, title: chatWindowTitle, home: home),
);

/// The app of a native window: [home] in the board's theme and wallpaper, following
/// every change the person makes in the main window.
Widget boardThemedApp(
  MissionBoard board, {
  required String title,
  required Widget home,
  Widget Function(Widget child)? around,
}) => AnimatedBuilder(
  animation: board,
  builder: (context, _) => OoMaterialApp(
    themeId: board.themeId,
    backdrop: board.backdrop,
    title: title,
    home: home,
    around: around,
  ),
);

/// Marks the app as running on sample data, not a gateway's.
class _DemoChip extends StatelessWidget {
  const _DemoChip();

  @override
  Widget build(BuildContext context) =>
      MediaQuery.sizeOf(context).width < OoBreakpoints.phone
      ? const Tooltip(
          message: 'Demo data',
          child: Icon(Icons.science_outlined, semanticLabel: 'Demo data'),
        )
      : const Padding(
          padding: EdgeInsets.only(right: 8),
          child: Chip(
            avatar: Icon(Icons.science_outlined, size: 16),
            label: Text('Demo data'),
            visualDensity: VisualDensity.compact,
          ),
        );
}

class MissionBoardPage extends StatefulWidget {
  const MissionBoardPage({
    required this.board,
    required this.desktopWindows,
    this.chat,
    required this.route,
    required this.onRoute,
    this.onFollow,
    this.openedByMoneypenny = false,
    this.notice,
    this.onDismissNotice,
    super.key,
  });

  final MissionBoard board;
  final bool desktopWindows;

  /// The conversation with Moneypenny; none in the preview or before sign-in.
  final MoneypennyChat? chat;

  /// The page shown and its filters.
  final OoRoute route;

  /// Opens another route: a new history entry for another page, a replaced one for a
  /// filter of this page.
  final ValueChanged<OoRoute> onRoute;

  /// Opens a route from one of Moneypenny's links or cards: always a new history entry, and
  /// marked as hers; [onRoute] where unset.
  final ValueChanged<OoRoute>? onFollow;

  /// Whether one of her links or cards opened [route]; the page then says so.
  final bool openedByMoneypenny;

  /// Why a link opened Overview instead of its page, until dismissed.
  final String? notice;
  final VoidCallback? onDismissNotice;

  @override
  State<MissionBoardPage> createState() => _MissionBoardPageState();
}

class _MissionBoardPageState extends State<MissionBoardPage> {
  /// Opens the app page one of her views, links or navigation cards points to
  /// (`app:/missions?operation_id=G`); a link that is not a route is ignored. An expanded chat
  /// docks and one over the page closes, so the page is in view. Opening only reads.
  void _openLink(String link) {
    final OoRoute route;
    try {
      route = OoRoute.parseUri(link);
    } on FormatException {
      return;
    }
    if (!mounted) return;
    if (widget.chat case final chat?) {
      switch (chatPlacement(chat.layout, MediaQuery.sizeOf(context).width)) {
        case ChatPlacement.centre:
          chat.dock();
        case ChatPlacement.sheet || ChatPlacement.fullScreen:
          chat.collapse();
        case _:
      }
    }
    (widget.onFollow ?? widget.onRoute)(route);
  }

  bool get _canReadRoles =>
      widget.board.demo ||
      (widget.board.userSession?.operations.any(
            (operation) => operation.actions.contains('agent.read'),
          ) ??
          false);

  /// Every page this person's permissions open; the shell puts them in the rail's groups.
  List<OoPage> _pages(MissionBoard board) => [
    OoPage.overview,
    OoPage.operations,
    OoPage.missions,
    OoPage.runs,
    if (_canReadRoles || board.canReadRoster) OoPage.agents,
    OoPage.stations,
    if (board.canOpenCharges) OoPage.charges,
    if (board.greenInkOperations.isNotEmpty ||
        board.classAuthorizationOperations.isNotEmpty)
      OoPage.greenInk,
    if (board.proposalOperations.isNotEmpty) OoPage.briefings,
    // What everyone knows is read by whoever signs in, so the page is always there.
    OoPage.reports,
    if (board.canReadRecords('sandboxes')) OoPage.sandboxes,
    if (_secretHomes.any((home) => board.canReadRecords(home.kind)))
      OoPage.secrets,
    if (board.canReadRecords('theaters') ||
        board.stationBoard.stations.isNotEmpty)
      OoPage.theaters,
    if (_systemHomes.any((home) => board.canReadRecords(home.kind)))
      OoPage.systemSettings,
    if (board.proposalOperations.isNotEmpty) OoPage.newMission,
    if (board.canReadRecords('loadouts')) OoPage.loadouts,
    if (board.canReadRecords('overlays')) OoPage.overlays,
    if (board.canReadRecords('mcps')) OoPage.mcpServers,
    if (board.poolOperations.isNotEmpty || board.canReadRecords('pools'))
      OoPage.pools,
    if (board.sleeperOperations.isNotEmpty) OoPage.sleepers,
    if (board.timelineOperations.isNotEmpty) OoPage.timeline,
    if (board.demo || board.canReadAudit) OoPage.audit,
    if (board.canOpenAccess) OoPage.access,
    if (board.canOpenCompartments) OoPage.compartments,
    if (board.moneypennyServed && !board.agentLinksForbidden) OoPage.ownAgent,
    OoPage.profile,
  ];

  void _openRun(BuildContext context, RunSummary run) {
    if (widget.desktopWindows) {
      openRunWindow(context, run, widget.board);
    } else {
      openRunPage(context, run, widget.board);
    }
  }

  void _open(OoPage page) => _openRoute(OoRoute(page));

  /// Opens a route chosen from Moneypenny's menu: docks an expanded chat and collapses a
  /// modal or full-screen one so the page is visible.
  void _openFromChat(OoRoute route) {
    if (widget.chat case final chat?) {
      switch (chatPlacement(chat.layout, MediaQuery.sizeOf(context).width)) {
        case ChatPlacement.centre:
          chat.dock();
        case ChatPlacement.sheet || ChatPlacement.fullScreen:
          chat.collapse();
        case _:
      }
    }
    widget.onRoute(route);
  }

  /// Opens a page of the person's own choosing: an expanded chat hides the page, so it docks.
  void _openRoute(OoRoute route) {
    if (widget.chat case final chat? when chat.layout == ChatLayout.expanded) {
      chat.dock();
    }
    widget.onRoute(route);
  }

  /// The board sources the page shows, whose staleness it says.
  static List<BoardSource> _sourcesOf(OoPage page) => switch (page) {
    OoPage.overview || OoPage.pages => const [
      BoardSource.board,
      BoardSource.stations,
      ...attentionSources,
    ],
    OoPage.missions => const [BoardSource.board, BoardSource.missions],
    OoPage.operations || OoPage.runs => const [BoardSource.board],
    OoPage.stations || OoPage.theaters => const [BoardSource.stations],
    _ => const [],
  };

  /// The tab a person picks, kept in the route.
  void _tab(OoRoute route, String tab) =>
      widget.onRoute(route.withField('tab', tab));

  static Iterable<OoRecordHome> get _systemHomes =>
      OoRecordHome.values.where((home) => home.page == OoPage.systemSettings);
  static const _secretHomes = [
    OoRecordHome.secret,
    OoRecordHome.secretProvider,
  ];

  Widget _recordHome(OoRoute route, OoRecordHome home) => RecordHomeView(
    board: widget.board,
    home: home,
    route: route,
    onRoute: widget.onRoute,
  );

  /// A family's reported or operational view and its configuration share one page.
  Widget _withConfiguration(
    OoRoute route,
    OoRecordHome home,
    Widget overview, {
    String overviewLabel = 'Overview',
    bool canSeeOverview = true,
  }) {
    if (!widget.board.canReadRecords(home.kind) && route['section'] == null) {
      return overview;
    }
    return OoTabs(
      selected: route['section'],
      empty: 'This account may not read ${home.label}.',
      onSelect: (section) => widget.onRoute(
        section == 'overview' ? OoRoute(route.page) : home.route(),
      ),
      tabs: [
        if (canSeeOverview) ('overview', overviewLabel, overview),
        if (widget.board.canReadRecords(home.kind) || route['section'] != null)
          (
            'configuration',
            'Configuration',
            _recordHome(route['section'] != null ? route : home.route(), home),
          ),
      ],
    );
  }

  Widget _agentPage(OoRoute route) {
    final board = widget.board;
    final onRoute = widget.onRoute;
    final home = route['section'] == 'role_configuration'
        ? OoRecordHome.role
        : OoRecordHome.agent;
    if (route['section'] != null) {
      return Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          if (_canReadRoles)
            TextButton(
              onPressed: () => onRoute(
                OoRoute(OoPage.agents).withField(
                  'tab',
                  home == OoRecordHome.role ? 'roles' : 'agents',
                ),
              ),
              child: Text(
                home == OoRecordHome.role
                    ? 'Operational roles'
                    : 'Operational Agents',
              ),
            ),
          Expanded(child: _recordHome(route, home)),
        ],
      );
    }
    return AgentsHost(
      board: board,
      route: route,
      onRoute: onRoute,
      table: OoTabs(
        empty: 'No Agents are available to this account.',
        selected: route['tab'],
        onSelect: (tab) => _tab(route, tab),
        tabs: [
          (
            'agents',
            'Agents',
            _agentListWithConfiguration(
              OoRecordHome.agent,
              _canReadRoles
                  ? AgentsPage(board: board, route: route, onRoute: onRoute)
                  : null,
            ),
          ),
          (
            'roles',
            'Roles',
            _agentListWithConfiguration(
              OoRecordHome.role,
              _canReadRoles
                  ? AgentRolesPage(board: board, route: route, onRoute: onRoute)
                  : null,
            ),
          ),
        ],
      ),
    );
  }

  Widget _agentListWithConfiguration(OoRecordHome home, Widget? list) {
    if (list == null) return _recordHome(home.route(), home);
    if (!widget.board.canReadRoster) return list;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        TextButton(
          onPressed: () => widget.onRoute(home.route()),
          child: Text(
            home == OoRecordHome.role
                ? 'Global role configuration'
                : 'Global Agent configuration',
          ),
        ),
        Expanded(child: list),
      ],
    );
  }

  Widget _pageBody(BuildContext context, OoRoute route, List<OoPage> pages) =>
      AnimatedBuilder(
        animation: Listenable.merge([widget.board, ?widget.chat]),
        builder: (context, _) {
          final board = widget.board;
          final onRoute = widget.onRoute;
          return switch (route.page) {
            OoPage.overview || OoPage.pages => OverviewPage(
              board: board,
              pages: pages,
              onOpen: _open,
              activityEvery: board.limits.refresh.overview,
              onRoute: _openRoute,
            ),
            OoPage.operations
                when route['section'] != null ||
                    (route['tab'] == 'configuration' &&
                        route['operation_id'] != null &&
                        !(board.userSession?.operations.any(
                              (op) => op.operationId == route['operation_id'],
                            ) ??
                            false)) =>
              Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  TextButton(
                    onPressed: () => _open(OoPage.operations),
                    child: const Text('Back to Operations'),
                  ),
                  Expanded(
                    child: _recordHome(
                      route.withField(
                        'key',
                        route['key'] ?? route['operation_id'],
                      ),
                      OoRecordHome.operation,
                    ),
                  ),
                ],
              ),
            OoPage.operations => OperationsPage(
              board: board,
              route: route,
              onRoute: onRoute,
              pages: pages,
            ),
            OoPage.missions => MissionsPage(
              board: board,
              route: route,
              onRoute: onRoute,
              desktopWindows: widget.desktopWindows,
              pages: pages,
              onDraftMission: _draftMission(route),
            ),
            OoPage.newMission => NewMissionPage(
              board: board,
              route: route,
              onRoute: onRoute,
              onDraft: _draftMission(route),
            ),
            OoPage.runs => RunsPage(
              board: board,
              route: route,
              onRoute: onRoute,
              onOpen: (run) => _openRun(context, run),
            ),
            OoPage.agents => _agentPage(route),
            OoPage.profile => PersonHub(
              board: board,
              route: route,
              onRoute: onRoute,
            ),
            OoPage.stations
                when route['section'] != null ||
                    (route['station_id'] == null && route['tab'] == null) =>
              _withConfiguration(
                route,
                OoRecordHome.station,
                StationsPage(board: board, route: route, onRoute: onRoute),
                overviewLabel: 'Stations',
              ),
            OoPage.stations => StationsPage(
              board: board,
              route: route,
              onRoute: onRoute,
            ),
            OoPage.theaters => _withConfiguration(
              route,
              OoRecordHome.theater,
              StationTheatersTab(board: board.stationBoard),
              overviewLabel: 'Reported Theaters',
            ),
            OoPage.greenInk => OoTabs(
              empty: 'No green ink is available to this account.',
              selected: route['tab'],
              onSelect: (tab) => _tab(route, tab),
              tabs: [
                if (board.greenInkOperations.isNotEmpty ||
                    (board.greenInkInboxOperations.isNotEmpty &&
                        (route['request_id'] != null ||
                            route['tab'] == 'inbox' ||
                            (board.attention?.items.any(
                                  (item) => item.kind == 'green_ink',
                                ) ??
                                false))))
                  (
                    'inbox',
                    'Inbox',
                    GreenInkPage(board: board, route: route, onRoute: onRoute),
                  ),
                if (board.greenInkOperations.isNotEmpty)
                  (
                    'expired',
                    'Expired',
                    ExpiredGreenInkPage(
                      board: board,
                      route: route,
                      onRoute: onRoute,
                    ),
                  ),
                if (board.classAuthorizationOperations.isNotEmpty)
                  (
                    'classes',
                    'Class authorisations',
                    ClassAuthorizationsPage(
                      board: board,
                      route: route,
                      onRoute: onRoute,
                    ),
                  ),
              ],
            ),
            OoPage.briefings => OoTabs(
              empty: 'No briefings are available to this account.',
              selected: route['tab'],
              onSelect: (tab) => _tab(route, tab),
              tabs: [
                (
                  'proposals',
                  'Mission proposals',
                  MissionProposalsPage(
                    board: board,
                    route: route,
                    onRoute: onRoute,
                  ),
                ),
                (
                  'held',
                  'Held briefs',
                  HeldBriefsPage(board: board, route: route, onRoute: onRoute),
                ),
              ],
            ),
            OoPage.roster =>
              const SizedBox.shrink(), // The router redirects legacy links.
            OoPage.systemSettings => RecordSections(
              board: board,
              homes: _systemHomes,
              route: route,
              onRoute: onRoute,
            ),
            OoPage.secrets => RecordSections(
              board: board,
              homes: _secretHomes,
              route: route,
              onRoute: onRoute,
            ),
            OoPage.sandboxes => _recordHome(route, OoRecordHome.sandbox),
            OoPage.loadouts => _withConfiguration(
              route,
              OoRecordHome.loadout,
              LoadoutsPage(
                api: BoardQuartermaster(board),
                focus: route['section'] == null ? route['key'] : null,
                onFocus: (key) => onRoute(route.withField('key', key)),
              ),
              overviewLabel: 'Loadouts',
            ),
            OoPage.overlays => _withConfiguration(
              route,
              OoRecordHome.overlay,
              OverlaysPage(
                api: BoardQuartermaster(board),
                focus: route['section'] == null ? route['key'] : null,
                onFocus: (key) => onRoute(route.withField('key', key)),
              ),
              overviewLabel: 'Overlays',
            ),
            OoPage.mcpServers => _withConfiguration(
              route,
              OoRecordHome.mcp,
              McpServersPage(
                api: BoardQuartermaster(board),
                focus: route['section'] == null ? route['key'] : null,
                onFocus: (key) => onRoute(route.withField('key', key)),
              ),
              overviewLabel: 'MCP Servers',
            ),
            OoPage.pools => _withConfiguration(
              route,
              OoRecordHome.pool,
              AccountPoolsPage(
                board: board,
                route: route,
                onRoute: onRoute,
                refreshEvery: board.limits.refresh.pools,
              ),
              overviewLabel: 'Usage',
              canSeeOverview: board.poolOperations.isNotEmpty,
            ),
            OoPage.sleepers => SleepersPage(
              board: board,
              route: route,
              onRoute: onRoute,
              refreshEvery: board.limits.refresh.slow,
            ),
            OoPage.charges => ChargesPage(
              board: board,
              route: route,
              onRoute: onRoute,
              refreshEvery: board.limits.refresh.slow,
            ),
            OoPage.reports => ReportsPage(
              board: board,
              route: route,
              onRoute: onRoute,
            ),
            OoPage.timeline => OperationTimelinePage(
              board: board,
              route: route,
              onRoute: onRoute,
              refreshEvery: board.limits.refresh.timeline,
            ),
            OoPage.audit => AuditLogPage(
              board: board,
              route: route,
              onRoute: onRoute,
            ),
            OoPage.access => AccessPage(
              board: board,
              route: route,
              onRoute: onRoute,
            ),
            OoPage.compartments => CompartmentsPage(
              board: board,
              route: route,
              onRoute: onRoute,
            ),
            OoPage.ownAgent => OwnAgentPage(
              api: board,
              refreshEvery: board.limits.refresh.slow,
              agentSettings: board.limits.agents,
              person: board.userSession?.personId,
            ),
          };
        },
      );

  /// Opens the conversation on a Mission draft for an Operation; null where there is no
  /// Moneypenny to draft with.
  ValueChanged<String>? _draftMission(OoRoute route) =>
      widget.board.demo || widget.chat == null
      ? null
      : (operationId) {
          widget.chat?.open();
          widget.chat?.controller.ask(
            'I want to start a new Mission in Operation $operationId. '
            'Draft it for me: ask only for what you cannot find out, '
            'then propose it.',
            route: route,
          );
        };

  /// Copies the web link of the current page, `<OO_API origin>/#<route>`: the web app is
  /// served from the gateway's origin.
  Future<void> _copyLink(BuildContext context, OoRoute route) async {
    final link = '${widget.board.apiOrigin.origin}/#${route.location}';
    await Clipboard.setData(ClipboardData(text: link));
    if (context.mounted) {
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('Copied $link')));
    }
  }

  @override
  Widget build(BuildContext context) {
    final pages = _pages(widget.board);
    final requested = redirectRosterRoute(widget.route);
    final route = pages.contains(requested.page)
        ? requested
        : const OoRoute(OoPage.overview);
    widget.board.showPage(route.page);
    final chat = widget.chat;
    final width = MediaQuery.sizeOf(context).width;
    final phone = width < OoBreakpoints.phone;
    final notice = widget.notice;
    final shell = ChatShell(
      chat: chat,
      personId: widget.board.userSession?.personId,
      route: route,
      operations: [
        for (final operation
            in widget.board.userSession?.operations ??
                const <UserOperationAccess>[])
          operation.operationId,
      ],
      onLink: _openLink,
      onMemory: (context) => _openRoute(
        OoRoute(OoPage.reports).withField('report_kind', ['memory']),
      ),
      onOwnAgent: widget.board.canOwnAgent && !widget.board.agentLinksForbidden
          ? (context) => _openFromChat(const OoRoute(OoPage.ownAgent))
          : null,
      child: OoShell(
        pages: pages,
        page: route.page,
        onSelect: _open,
        search: (expanded) => AnimatedBuilder(
          animation: widget.board,
          builder: (context, _) => OoSearch(
            entries: () => boardSearch(
              board: widget.board,
              pages: [
                ..._pages(widget.board),
                if (widget.chat != null && !widget.board.demo) OoPage.pages,
              ],
              open: _openRoute,
              previewPlacement: _previewPlacement,
              askMoneypenny: widget.chat?.open,
            ),
            changes: widget.board,
            limit: widget.board.limits.pages.search,
            expanded: expanded,
          ),
        ),
        actions: [
          if (widget.board.demo) const _DemoChip(),
          if (!phone)
            Builder(
              builder: (context) => IconButton(
                tooltip: 'Copy link to this page',
                onPressed: () => unawaited(_copyLink(context, route)),
                icon: const Icon(Icons.link),
              ),
            ),
          if (chat != null) MoneypennyButton(chat: chat),
          AnimatedBuilder(
            animation: widget.board,
            builder: (context, _) => AttentionBell(
              board: widget.board,
              pages: pages,
              onOpen: _openRoute,
            ),
          ),
          const SizedBox(width: 4),
          AnimatedBuilder(
            animation: widget.board,
            builder: (context, _) => UserChip(
              run: widget.board.userSession,
              compact: width < OoBreakpoints.wide,
              onPressed: () => unawaited(
                showOperatorPopover(
                  context,
                  widget.board,
                  onOpenAccount: () => _openRoute(profileRoute()),
                ),
              ),
            ),
          ),
        ],
        body: ChatRegion(
          chat: chat,
          pageLabel: route.page.label,
          child: Column(
            children: [
              if (notice != null)
                MaterialBanner(
                  content: Text(notice),
                  leading: const Icon(Icons.link_off),
                  actions: [
                    TextButton(
                      onPressed: widget.onDismissNotice,
                      child: const Text('Dismiss'),
                    ),
                  ],
                ),
              if (widget.openedByMoneypenny) const OpenedByMoneypenny(),
              AnimatedBuilder(
                animation: widget.board,
                builder: (context, _) => Column(
                  children: [
                    GatewayStrip(board: widget.board),
                    SignInEndingStrip(board: widget.board),
                    FreshnessNote(
                      board: widget.board,
                      sources: _sourcesOf(route.page),
                    ),
                  ],
                ),
              ),
              OoPageHeading(route.page),
              Expanded(
                child: OoPrincipalsScope(
                  principals: widget.board.principals,
                  child: OoLinks(
                    pages: pages,
                    onRoute: _openRoute,
                    child: _pageBody(context, route, pages),
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
    // Pages that point at a Run (a charge, a Mission's live Run) open the chat on it.
    return chat == null || chat.talk == null
        ? shell
        : RunTalkScope(open: chat.showTalk, child: shell);
  }

  void _previewPlacement(String operation) {
    unawaited(
      showDialog<void>(
        context: context,
        builder: (context) => AlertDialog(
          scrollable: true,
          content: SizedBox(
            width: 600,
            child: PlacementPanel(
              board: widget.board,
              initialOperation: operation,
            ),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.of(context).pop(),
              child: const Text('Close'),
            ),
          ],
        ),
      ),
    );
  }
}

/// Every Theater each Station reports, with what it can do and why it may not be used.
class StationTheatersTab extends StatelessWidget {
  const StationTheatersTab({
    required this.board,
    this.stationId,
    this.theaterId,
    super.key,
  });

  final StationBoardSummary board;

  /// Only this Station's Theaters, and of them only [theaterId], when given.
  final String? stationId;
  final String? theaterId;

  @override
  Widget build(BuildContext context) {
    final theaters = [
      for (final station in board.stations)
        if (stationId == null || station.stationId == stationId)
          for (final theater in station.theaters)
            if (theaterId == null || theater.id == theaterId)
              (station, theater),
    ];
    if (theaters.isEmpty) {
      return OoEmptyState(
        icon: OoIconName.theaters,
        title: switch ((stationId, theaterId)) {
          (final station?, final theater?) =>
            'Station $station reports no Theater $theater.',
          (final station?, null) => 'Station $station reports no Theater.',
          _ => 'No Station reports a Theater.',
        },
        body:
            'A Theater is where a Run runs, reached through a Station. Each Station lists '
            'its own in its `theaters` file, or in the roster.',
      );
    }
    final tokens = OoTokens.of(context);
    final muted = tokens.muted;
    return ListView.separated(
      padding: const EdgeInsets.all(24),
      itemCount: theaters.length,
      separatorBuilder: (_, _) => const SizedBox(height: 8),
      itemBuilder: (context, index) {
        final (station, theater) = theaters[index];
        return Card(
          child: ListTile(
            leading: const OoIcon(OoIconName.theaters),
            title: Text('Theater ${theater.id}'),
            subtitle: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                OoLink(
                  'Station ${station.stationId}',
                  route: OoLinkTo.station(station.stationId),
                ),
                Text(theater.description, style: TextStyle(color: muted)),
                if (theater.unavailable case final reason?)
                  Text(
                    'Unavailable: $reason',
                    key: Key('theater-unavailable-${theater.id}'),
                    style: TextStyle(color: tokens.danger),
                  ),
                if (theater.notices.isNotEmpty)
                  SettingsNotices(theater.notices),
              ],
            ),
            isThreeLine: true,
          ),
        );
      },
    );
  }
}

class AuditEntrySummary {
  const AuditEntrySummary({
    required this.id,
    required this.actor,
    required this.action,
    required this.operation,
    this.resource,
    required this.target,
    required this.at,
    this.actorName,
  });

  final String id;
  final String actor;
  final String action;
  final String operation;
  final String? resource;
  final String target;
  final double at;

  /// The name of the person who acted, when the gateway has seen them sign in.
  final String? actorName;

  factory AuditEntrySummary.fromJson(Map<String, dynamic> json) =>
      AuditEntrySummary(
        id: json['id'] as String,
        actor: json['actor'] as String,
        action: json['action'] as String,
        operation: json['operation'] as String,
        resource: json['resource'] as String?,
        target: json['target'] as String,
        at: (json['at'] as num).toDouble(),
        actorName: json['actor_name'] as String?,
      );
}

class MissionProposalsPage extends StatefulWidget {
  const MissionProposalsPage({
    required this.board,
    required this.route,
    required this.onRoute,
    super.key,
  });

  final MissionBoard board;

  /// A Briefings route: its `operation_id` and `item_id` (a proposal ID).
  final OoRoute route;
  final ValueChanged<OoRoute> onRoute;

  @override
  State<MissionProposalsPage> createState() => _MissionProposalsPageState();
}

class _MissionProposalsPageState extends State<MissionProposalsPage> {
  Future<List<MissionProposalSummary>>? _proposals;
  bool _deciding = false;

  List<String> get _operations => widget.board.proposalOperations;

  /// The route's Operation, else the first this person may create Missions in.
  String? get _operationId =>
      widget.route['operation_id'] ??
      (_operations.isEmpty ? null : _operations.first);

  void _load() {
    final operationId = _operationId;
    _proposals = operationId != null && _operations.contains(operationId)
        ? widget.board.loadMissionProposals(operationId)
        : null;
  }

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(MissionProposalsPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.route['operation_id'] != widget.route['operation_id']) {
      _load();
    }
  }

  void _selectOperation(String? operationId) {
    if (operationId == null) return;
    widget.onRoute(
      widget.route.without('item_id').withField('operation_id', operationId),
    );
  }

  Future<void> _decide(
    MissionProposalSummary proposal, {
    required bool approve,
  }) async {
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text(approve ? 'Approve Mission proposal?' : 'Reject proposal?'),
        content: Text(
          approve
              ? 'Queue “${proposal.title}” as a Mission in ${OperationNames.of(proposal.operationId)}? M will assign it under the Operation policy.'
              : 'Reject “${proposal.title}” and keep it out of runnable intake?',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(context).pop(false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(context).pop(true),
            child: Text(approve ? 'Approve and queue' : 'Reject'),
          ),
        ],
      ),
    );
    if (confirmed != true || !mounted) return;
    setState(() => _deciding = true);
    try {
      await widget.board.decideMissionProposal(
        operationId: proposal.operationId,
        proposalId: proposal.id,
        approve: approve,
      );
      if (!mounted) return;
      setState(() {
        _proposals = widget.board.loadMissionProposals(proposal.operationId);
      });
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(
          content: Text(
            approve ? 'Proposal queued as a Mission.' : 'Proposal rejected.',
          ),
        ),
      );
    } on Object catch (error) {
      if (mounted) {
        ScaffoldMessenger.of(context)
            .showSnackBar(SnackBar(content: Text(error.toString())));
      }
    } finally {
      if (mounted) setState(() => _deciding = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final operations = _operations;
    final operationId = _operationId;
    final itemId = widget.route['item_id'];
    if (operations.isNotEmpty &&
        operationId != null &&
        !operations.contains(operationId)) {
      return Center(
        child: Text(
          'Operation ${OperationNames.of(operationId)} does not grant this account Mission creation.',
        ),
      );
    }
    return Padding(
      padding: const EdgeInsets.all(24),
      child: operations.isEmpty
          ? const Center(
              child: Text('No Operations grant Mission creation access.'),
            )
          : Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                ConstrainedBox(
                  constraints: const BoxConstraints(maxWidth: 420),
                  child: DropdownButtonFormField<String>(
                    // Keyed so that a route change replaces the field's first value.
                    key: ValueKey(operationId),
                    initialValue: operationId,
                    decoration: const InputDecoration(labelText: 'Operation'),
                    items: operations
                        .map(
                          (id) => DropdownMenuItem(value: id, child: Text(id)),
                        )
                        .toList(growable: false),
                    onChanged: _selectOperation,
                  ),
                ),
                const SizedBox(height: 8),
                OoFilterBar(
                  route: widget.route,
                  onRoute: widget.onRoute,
                  padding: EdgeInsets.zero,
                ),
                const SizedBox(height: 8),
                Row(
                  children: [
                    Expanded(
                      child: Text(
                        'An Agent asks to start this work; none of it runs until you approve it.',
                        style: Theme.of(context).textTheme.titleMedium,
                      ),
                    ),
                    IconButton(
                      tooltip: 'Refresh proposals',
                      onPressed: operationId == null || _deciding
                          ? null
                          : () => setState(() {
                              _proposals = widget.board.loadMissionProposals(
                                operationId,
                              );
                            }),
                      icon: const Icon(Icons.refresh),
                    ),
                  ],
                ),
                if (widget.board.demo)
                  const Align(
                    alignment: Alignment.centerLeft,
                    child: Chip(label: Text('Demo data: decisions are off')),
                  ),
                const SizedBox(height: 8),
                if (operationId != null)
                  ConstrainedBox(
                    // The Mission proposals below keep the page's room to scroll.
                    constraints: BoxConstraints(
                      maxHeight: MediaQuery.sizeOf(context).height / 2,
                    ),
                    child: SingleChildScrollView(
                      child: IssueProposalsPanel(
                        board: widget.board,
                        operationId: operationId,
                        itemId: itemId,
                      ),
                    ),
                  ),
                Expanded(
                  child: FutureBuilder<List<MissionProposalSummary>>(
                    future: _proposals,
                    builder: (context, snapshot) {
                      if (snapshot.hasError) {
                        return Center(child: Text(snapshot.error.toString()));
                      }
                      if (!snapshot.hasData) {
                        return const Center(child: CircularProgressIndicator());
                      }
                      final proposals = [
                        for (final proposal in snapshot.data!)
                          if (itemId == null || proposal.id == itemId) proposal,
                      ];
                      if (proposals.isEmpty) {
                        return Center(
                          child: Text(
                            itemId == null
                                ? 'No pending Mission proposals. An Agent proposes a Mission '
                                      'here, and it runs only once you approve it.'
                                : 'No pending Mission proposal $itemId in Operation '
                                      '${OperationNames.of('$operationId')}.',
                          ),
                        );
                      }
                      return ListView.separated(
                        itemCount: proposals.length,
                        separatorBuilder: (context, index) =>
                            const SizedBox(height: 12),
                        itemBuilder: (context, index) {
                          final proposal = proposals[index];
                          return Card(
                            child: Padding(
                              padding: const EdgeInsets.all(16),
                              child: Column(
                                crossAxisAlignment: CrossAxisAlignment.start,
                                children: [
                                  Text(
                                    proposal.title,
                                    style: Theme.of(context)
                                        .textTheme
                                        .titleMedium,
                                  ),
                                  const SizedBox(height: 8),
                                  SelectableText(proposal.body),
                                  const SizedBox(height: 12),
                                  OoLinkLine([
                                    (
                                      'Proposed by ${proposal.proposerAgentId}',
                                      OoLinkTo.agent(
                                        proposal.proposerAgentId,
                                        operation: proposal.operationId,
                                      ),
                                    ),
                                    (
                                      'Parent Mission ${proposal.parentMissionId}',
                                      OoLinkTo.mission(
                                        proposal.operationId,
                                        proposal.parentMissionId,
                                      ),
                                    ),
                                    (
                                      'Run ${proposal.proposerRunId}',
                                      OoLinkTo.run(
                                        proposal.operationId,
                                        proposal.proposerRunId,
                                      ),
                                    ),
                                  ], style: DefaultTextStyle.of(context).style),
                                  if (proposal.role != null ||
                                      proposal.tags.isNotEmpty)
                                    Padding(
                                      padding: const EdgeInsets.only(top: 6),
                                      child: Text(
                                        [
                                          if (proposal.role != null)
                                            'Role: ${proposal.role}',
                                          if (proposal.tags.isNotEmpty)
                                            'Tags: ${proposal.tags.join(', ')}',
                                        ].join(' · '),
                                      ),
                                    ),
                                  const SizedBox(height: 6),
                                  ...switch (proposal.vetting) {
                                    null => [
                                      const Text('Vetting: not finished'),
                                    ],
                                    [] => [
                                      const Text('Vetting: nothing found'),
                                    ],
                                    final findings => [
                                      const Text('Vetting found:'),
                                      for (final finding in findings)
                                        Text('• ${finding.line}'),
                                    ],
                                  },
                                  const SizedBox(height: 12),
                                  Wrap(
                                    spacing: 8,
                                    children: [
                                      OutlinedButton.icon(
                                        onPressed:
                                            _deciding || widget.board.demo
                                            ? null
                                            : () => _decide(
                                                proposal,
                                                approve: false,
                                              ),
                                        icon: const Icon(Icons.close),
                                        label: const Text('Reject'),
                                      ),
                                      FilledButton.icon(
                                        onPressed:
                                            _deciding || widget.board.demo
                                            ? null
                                            : () => _decide(
                                                proposal,
                                                approve: true,
                                              ),
                                        icon: const Icon(
                                          Icons.playlist_add_check,
                                        ),
                                        label: const Text('Approve and queue'),
                                      ),
                                    ],
                                  ),
                                ],
                              ),
                            ),
                          );
                        },
                      );
                    },
                  ),
                ),
              ],
            ),
    );
  }
}

class StationSettingsPage extends StatefulWidget {
  const StationSettingsPage({
    required this.board,
    required this.route,
    required this.onRoute,
    this.embedded = false,
    super.key,
  });

  final MissionBoard board;

  /// A Stations route: its `station_id` picks the Station.
  final OoRoute route;
  final ValueChanged<OoRoute> onRoute;

  /// Whether a Station's hub shows it: the route's Station is the one, so there is no choice
  /// of Station.
  final bool embedded;

  @override
  State<StationSettingsPage> createState() => _StationSettingsPageState();
}

class _StationSettingsPageState extends State<StationSettingsPage> {
  final _capacity = TextEditingController();
  final _minFreeMemory = TextEditingController();
  final _maxCpu = TextEditingController();
  String? _stationId;
  Future<StationSettingsSummary>? _settings;
  bool _saving = false;

  List<String> get _stations => widget.board.demo
      ? const ['station-control-01']
      : widget.board.readableStations;

  /// The route's Station, else the first that can run Missions among those whose settings
  /// this person may read: a control-only Station has no execution to set.
  String? get _routeStation =>
      widget.route['station_id'] ??
      _stations.where(_runsMissions).firstOrNull ??
      _stations.firstOrNull;

  bool _runsMissions(String stationId) =>
      widget.board.stationBoard.stations.any(
        (station) =>
            station.stationId == stationId &&
            station.roles.contains('execution'),
      );

  @override
  void initState() {
    super.initState();
    final station = _routeStation;
    if (station != null && _stations.contains(station)) _load(station);
  }

  @override
  void didUpdateWidget(StationSettingsPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    final station = _routeStation;
    if (station != _stationId &&
        station != null &&
        _stations.contains(station)) {
      _load(station);
    }
  }

  @override
  void dispose() {
    _capacity.dispose();
    _minFreeMemory.dispose();
    _maxCpu.dispose();
    super.dispose();
  }

  void _selectStation(String? stationId) {
    if (stationId == null) return;
    widget.onRoute(
      widget.route.without('theater_id').withField('station_id', stationId),
    );
  }

  void _load(String stationId) {
    final settings = widget.board.loadStationSettings(stationId);
    setState(() {
      _stationId = stationId;
      _settings = settings;
    });
    unawaited(
      settings.then((value) {
        if (mounted && _stationId == stationId) {
          _capacity.text = '${value.maxConcurrentMissions}';
          _minFreeMemory.text = '${value.minFreeMemoryMb}';
          _maxCpu.text = '${value.maxCpuPercent}';
        }
      }),
    );
  }

  Future<void> _save() async {
    final stationId = _stationId;
    final capacity = int.tryParse(_capacity.text.trim());
    final minFreeMemory = int.tryParse(_minFreeMemory.text.trim());
    final maxCpu = int.tryParse(_maxCpu.text.trim());
    String? problem;
    if (capacity == null || capacity < 1 || capacity > 1024) {
      problem = 'Mission capacity must be from 1 to 1,024.';
    } else if (minFreeMemory == null || minFreeMemory < 0) {
      problem = 'Minimum free memory must be a whole number of MiB, 0 or more.';
    } else if (maxCpu == null || maxCpu < 0 || maxCpu > 100) {
      problem = 'Maximum CPU must be a whole percent from 0 to 100.';
    }
    if (stationId == null || problem != null) {
      ScaffoldMessenger.of(
        context,
      ).showSnackBar(SnackBar(content: Text(problem ?? 'Choose a Station.')));
      return;
    }
    setState(() => _saving = true);
    try {
      await widget.board.saveStationSettings(
        stationId,
        capacity!,
        minFreeMemoryMb: minFreeMemory,
        maxCpuPercent: maxCpu,
      );
      if (!mounted) return;
      setState(() => _settings = widget.board.loadStationSettings(stationId));
      ScaffoldMessenger.of(
        context,
      ).showSnackBar(const SnackBar(content: Text('Station settings saved.')));
    } on Object catch (error) {
      if (mounted) {
        ScaffoldMessenger.of(context)
            .showSnackBar(SnackBar(content: Text(error.toString())));
      }
    } finally {
      if (mounted) setState(() => _saving = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final stations = _stations;
    if (stations.isEmpty) {
      return const Center(child: Text('No Stations grant settings access.'));
    }
    final station = _routeStation;
    if (station != null && !stations.contains(station)) {
      return Center(
        child: Text(
          'Station $station does not grant this account settings access.',
        ),
      );
    }
    return Padding(
      padding: const EdgeInsets.all(24),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          if (!widget.embedded) ...[
            ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 420),
              child: DropdownButtonFormField<String>(
                // Keyed so that a route change replaces the field's first value.
                key: ValueKey(_stationId),
                initialValue: _stationId,
                decoration: const InputDecoration(labelText: 'Station'),
                items: [
                  for (final station in stations)
                    DropdownMenuItem(value: station, child: Text(station)),
                ],
                onChanged: _selectStation,
              ),
            ),
            const SizedBox(height: 20),
          ],
          Expanded(
            child: FutureBuilder<StationSettingsSummary>(
              future: _settings,
              builder: (context, snapshot) {
                if (snapshot.hasError) {
                  return const Center(
                    child: Text('Station settings are unavailable.'),
                  );
                }
                if (!snapshot.hasData) {
                  return const Center(child: CircularProgressIndicator());
                }
                final settings = snapshot.requireData;
                final board = widget.board.stationBoard;
                final notices = [
                  ...?board.stations
                      .where((item) => item.stationId == settings.stationId)
                      .firstOrNull
                      ?.settingsStatus,
                  ...board.gatewaySettingsStatus,
                ];
                final canConfigure =
                    !widget.board.demo &&
                    settings.executionEnabled &&
                    widget.board.canConfigureStation(settings.stationId);
                return ListView(
                  children: [
                    if (notices.isNotEmpty) ...[
                      SettingsNotices(notices),
                      const SizedBox(height: 20),
                    ],
                    Text(
                      'Execution',
                      style: Theme.of(context).textTheme.titleMedium,
                    ),
                    const SizedBox(height: 6),
                    if (!settings.executionEnabled)
                      const Text(
                        'Execution unavailable on this Station: it does not have the '
                        'execution role, so it runs no Missions and has no capacity to set.',
                        key: Key('station-execution-unavailable'),
                      )
                    else ...[
                      Text(
                        settings.configured
                            ? 'Configured through Outer Office. Changes apply to new Missions.'
                            : 'Current Station value. Save to establish an authorized live setting.',
                      ),
                      const SizedBox(height: 16),
                      ConstrainedBox(
                        constraints: const BoxConstraints(maxWidth: 320),
                        child: TextField(
                          key: const Key('station-capacity'),
                          controller: _capacity,
                          enabled: canConfigure && !_saving,
                          keyboardType: TextInputType.number,
                          decoration: const InputDecoration(
                            labelText: 'Maximum concurrent Missions',
                            helperText: 'Allowed range: 1–1,024',
                          ),
                        ),
                      ),
                    ],
                    const SizedBox(height: 20),
                    Text(
                      'Resource limits',
                      style: Theme.of(context).textTheme.titleMedium,
                    ),
                    const SizedBox(height: 6),
                    const Text(
                      'The Station and its Theaters take no new Missions with less free '
                      'memory or a busier CPU than this.',
                    ),
                    const SizedBox(height: 16),
                    ConstrainedBox(
                      constraints: const BoxConstraints(maxWidth: 320),
                      child: TextField(
                        key: const Key('station-min-free-memory'),
                        controller: _minFreeMemory,
                        enabled: canConfigure && !_saving,
                        keyboardType: TextInputType.number,
                        decoration: InputDecoration(
                          labelText: 'Minimum free memory (MiB)',
                          helperText:
                              'Default ${StationSettingsSummary.defaultMinFreeMemoryMb}; '
                              '0 turns the floor off',
                        ),
                      ),
                    ),
                    const SizedBox(height: 16),
                    ConstrainedBox(
                      constraints: const BoxConstraints(maxWidth: 320),
                      child: TextField(
                        key: const Key('station-max-cpu'),
                        controller: _maxCpu,
                        enabled: canConfigure && !_saving,
                        keyboardType: TextInputType.number,
                        decoration: InputDecoration(
                          labelText: 'Maximum CPU (%)',
                          helperText:
                              'Default ${StationSettingsSummary.defaultMaxCpuPercent}; '
                              '0–100, 100 turns the ceiling off',
                        ),
                      ),
                    ),
                    const SizedBox(height: 12),
                    if (canConfigure)
                      Align(
                        alignment: Alignment.centerLeft,
                        child: FilledButton.icon(
                          onPressed: _saving ? null : _save,
                          icon: const Icon(Icons.save_outlined),
                          label: Text(_saving ? 'Saving…' : 'Save settings'),
                        ),
                      ),
                    if (!widget.board.demo &&
                        widget.board.canReadRecords('station')) ...[
                      const SizedBox(height: 28),
                      Text(
                        'All settings',
                        style: Theme.of(context).textTheme.titleMedium,
                      ),
                      const SizedBox(height: 6),
                      const Text(
                        'Every runtime setting of a Station: limits, timeouts, scheduling, '
                        'vetting and the rest. Global defaults are read by every Station; '
                        'a Station\'s own settings win for that Station only.',
                      ),
                      const SizedBox(height: 12),
                      Wrap(
                        spacing: 12,
                        runSpacing: 8,
                        children: [
                          OutlinedButton.icon(
                            key: const Key('station-record-own'),
                            onPressed: () =>
                                unawaited(_editRecord(settings.stationId)),
                            icon: const Icon(Icons.tune),
                            label: Text(
                              widget.board.canManageRecords('station')
                                  ? 'Edit ${settings.stationId}\'s settings'
                                  : 'View ${settings.stationId}\'s settings',
                            ),
                          ),
                          OutlinedButton.icon(
                            key: const Key('station-record-global'),
                            onPressed: () => unawaited(_editRecord(null)),
                            icon: const Icon(Icons.public),
                            label: const Text('Global defaults'),
                          ),
                        ],
                      ),
                    ],
                    if (widget.board.demo) const DemoBanner(),
                  ],
                );
              },
            ),
          ),
        ],
      ),
    );
  }

  /// Opens the `station` record: the Station's own, or the global one every Station reads.
  Future<void> _editRecord(String? station) async {
    final board = widget.board;
    String? key;
    try {
      final records = await board.loadRoster('station', station: station);
      if (records.records.isNotEmpty) key = records.records.first.key;
    } on StateError catch (error) {
      if (mounted) {
        ScaffoldMessenger.of(context)
            .showSnackBar(SnackBar(content: Text(error.message)));
      }
      return;
    }
    if (!mounted) return;
    await showRecordEditor(
      context,
      board: board,
      kind: 'station',
      recordKey: key,
      station: station,
    );
  }
}

class AgentRolesPage extends StatefulWidget {
  const AgentRolesPage({
    required this.board,
    required this.route,
    required this.onRoute,
    super.key,
  });

  final MissionBoard board;

  /// An Agents route: its `operation_id` and `role`.
  final OoRoute route;
  final ValueChanged<OoRoute> onRoute;

  @override
  State<AgentRolesPage> createState() => _AgentRolesPageState();
}

class _AgentRolesPageState extends State<AgentRolesPage> {
  Future<List<AgentRoleSummary>>? _roles;

  List<String> get _operations =>
      widget.board.userSession?.operations
          .where(
            (operation) =>
                widget.board.canReadAgentRoles(operation.operationId),
          )
          .map((operation) => operation.operationId)
          .toList(growable: false) ??
      const [];

  /// The route's Operation, else the first whose roles this person may read.
  String? get _operationId =>
      widget.route['operation_id'] ??
      (_operations.isEmpty ? null : _operations.first);

  void _load() {
    final operationId = _operationId;
    _roles = operationId != null && _operations.contains(operationId)
        ? widget.board.loadAgentRoles(operationId)
        : null;
  }

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(AgentRolesPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.route['operation_id'] != widget.route['operation_id']) {
      _load();
    }
  }

  void _selectOperation(String? operationId) {
    if (operationId == null) return;
    widget.onRoute(
      widget.route.without('role').withField('operation_id', operationId),
    );
  }

  Future<void> _editRole([AgentRoleSummary? role]) async {
    final operationId = _operationId;
    if (operationId == null ||
        !widget.board.canConfigureAgentRoles(operationId)) {
      return;
    }
    final edited = await showOoFormEditor<AgentRoleSummary>(
      context: context,
      form: () => widget.board.loadRecordForm(
        'agent_roles',
        path:
            '/v1/user/operations/${Uri.encodeComponent(operationId)}/agent-role-form',
      ),
      title: role == null ? 'Add Agent role' : 'Edit ${role.id}',
      editor: (spec) => AgentRoleEditorDialog(initial: role, spec: spec),
    );
    if (edited == null || !mounted) return;
    try {
      await widget.board.saveAgentRole(operationId, edited);
      setState(() => _roles = widget.board.loadAgentRoles(operationId));
      if (mounted) {
        ScaffoldMessenger.of(context)
            .showSnackBar(const SnackBar(content: Text('Agent role saved.')));
      }
    } on Object catch (error) {
      if (mounted) {
        ScaffoldMessenger.of(context)
            .showSnackBar(SnackBar(content: Text(error.toString())));
      }
    }
  }

  Future<void> _removeRole(String roleId) async {
    final operationId = _operationId;
    if (operationId == null ||
        !widget.board.canConfigureAgentRoles(operationId)) {
      return;
    }
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text('Remove $roleId override?'),
        content: const Text(
          'Missions in this Operation will use the Station role definition again.',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(context).pop(false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(context).pop(true),
            child: const Text('Remove override'),
          ),
        ],
      ),
    );
    if (confirmed != true) return;
    try {
      await widget.board.deleteAgentRole(operationId, roleId);
      setState(() => _roles = widget.board.loadAgentRoles(operationId));
    } on Object catch (error) {
      if (mounted) {
        ScaffoldMessenger.of(context)
            .showSnackBar(SnackBar(content: Text(error.toString())));
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final operations = _operations;
    final operationId = _operationId;
    final canConfigure =
        operationId != null &&
        widget.board.canConfigureAgentRoles(operationId) &&
        !widget.board.demo;
    final roleId = widget.route['role'];
    if (operations.isNotEmpty &&
        operationId != null &&
        !operations.contains(operationId)) {
      return Center(
        child: Text(
          'Operation ${OperationNames.of(operationId)} does not grant this account Agent role access.',
        ),
      );
    }
    return Padding(
      padding: const EdgeInsets.all(24),
      child: operations.isEmpty
          ? const Center(child: Text('No Operations grant Agent role access.'))
          : Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                ConstrainedBox(
                  constraints: const BoxConstraints(maxWidth: 420),
                  child: DropdownButtonFormField<String>(
                    // Keyed so that a route change replaces the field's first value.
                    key: ValueKey(operationId),
                    initialValue: operationId,
                    decoration: const InputDecoration(labelText: 'Operation'),
                    items: operations
                        .map(
                          (id) => DropdownMenuItem(value: id, child: Text(id)),
                        )
                        .toList(growable: false),
                    onChanged: _selectOperation,
                  ),
                ),
                const SizedBox(height: 8),
                OoFilterBar(
                  route: widget.route,
                  onRoute: widget.onRoute,
                  padding: EdgeInsets.zero,
                ),
                const SizedBox(height: 12),
                Row(
                  children: [
                    Expanded(
                      child: Text(
                        'Role purpose and policy',
                        style: Theme.of(context).textTheme.titleMedium,
                      ),
                    ),
                    if (canConfigure)
                      FilledButton.icon(
                        onPressed: () => _editRole(),
                        icon: const Icon(Icons.add),
                        label: const Text('Add role'),
                      ),
                  ],
                ),
                const SizedBox(height: 12),
                Expanded(
                  child: FutureBuilder<List<AgentRoleSummary>>(
                    future: _roles,
                    builder: (context, snapshot) {
                      if (snapshot.hasError) {
                        return Center(child: Text(snapshot.error.toString()));
                      }
                      if (!snapshot.hasData) {
                        return const Center(child: CircularProgressIndicator());
                      }
                      final roles = [
                        for (final role in snapshot.data!)
                          if (roleId == null || role.id == roleId) role,
                      ];
                      if (roles.isEmpty) {
                        return Center(
                          child: Text(
                            roleId == null
                                ? 'No Agent roles are configured.'
                                : 'Role $roleId is not configured in Operation '
                                      '${OperationNames.of('$operationId')}.',
                          ),
                        );
                      }
                      return ListView.separated(
                        itemCount: roles.length,
                        separatorBuilder: (_, _) => const SizedBox(height: 8),
                        itemBuilder: (context, index) {
                          final role = roles[index];
                          return Card(
                            child: ListTile(
                              title: Text(role.id),
                              subtitle: Text('${role.purpose}\n${role.policy}'),
                              isThreeLine: true,
                              trailing: canConfigure
                                  ? Wrap(
                                      children: [
                                        IconButton(
                                          tooltip: 'Edit ${role.id}',
                                          onPressed: () => _editRole(role),
                                          icon: const Icon(Icons.edit_outlined),
                                        ),
                                        if (!role.operationOverride &&
                                            widget.board.canManageRecords(
                                              'roles',
                                            ))
                                          IconButton(
                                            tooltip:
                                                'Edit every setting of ${role.id}',
                                            onPressed: () => unawaited(
                                              showRecordEditor(
                                                context,
                                                board: widget.board,
                                                kind: 'roles',
                                                recordKey: role.id,
                                              ),
                                            ),
                                            icon: const Icon(Icons.tune),
                                          ),
                                        if (role.operationOverride)
                                          IconButton(
                                            tooltip:
                                                'Remove ${role.id} override',
                                            onPressed: () =>
                                                _removeRole(role.id),
                                            icon: const Icon(
                                              Icons.delete_outline,
                                            ),
                                          ),
                                      ],
                                    )
                                  : null,
                            ),
                          );
                        },
                      );
                    },
                  ),
                ),
              ],
            ),
    );
  }
}

class AgentRoleEditorDialog extends StatefulWidget {
  const AgentRoleEditorDialog({
    required this.initial,
    required this.spec,
    super.key,
  });

  final AgentRoleSummary? initial;
  final RecordFormSpec spec;

  @override
  State<AgentRoleEditorDialog> createState() => _AgentRoleEditorDialogState();
}

class _AgentRoleEditorDialogState extends State<AgentRoleEditorDialog> {
  late final _model = widget.spec.model(widget.initial?.toJson() ?? const {});
  Map<String, String> _problems = const {};

  @override
  void dispose() {
    _model.dispose();
    super.dispose();
  }

  void _save() {
    final fields = _model.value();
    final problems = <String, String>{..._model.issues};
    for (final key in ['id', 'purpose', 'policy']) {
      final value = _model.text(key)?.trim() ?? '';
      if (value.isEmpty) problems[key] = 'Required';
      fields[key] = value;
    }
    if (problems.isNotEmpty) {
      setState(() => _problems = problems);
      return;
    }
    Navigator.of(context).pop(AgentRoleSummary.fromJson(fields));
  }

  @override
  Widget build(BuildContext context) => AlertDialog(
    title: Text(
      widget.initial == null ? 'Add Agent role' : 'Edit ${widget.initial!.id}',
    ),
    content: SizedBox(
      width: 560,
      child: SingleChildScrollView(
        child: OoFormView(
          model: _model,
          problems: _problems,
          unavailable: {
            if (widget.initial != null)
              'id': 'The ID of an existing Agent role cannot be changed.',
          },
        ),
      ),
    ),
    actions: [
      TextButton(
        onPressed: () => Navigator.of(context).pop(),
        child: const Text('Cancel'),
      ),
      FilledButton(onPressed: _save, child: const Text('Save')),
    ],
  );
}

/// Where an audit record happened, as a name that opens it when it is a Station or Operation.
(String, OoRoute?) auditPlace(AuditEntrySummary record) {
  final resource = record.resource;
  if (resource == null) {
    return (
      'Operation ${OperationNames.of(record.operation)}',
      OoLinkTo.operation(record.operation),
    );
  }
  if (resource.startsWith('operation:')) {
    final id = resource.substring('operation:'.length);
    return ('Operation ${OperationNames.of(id)}', OoLinkTo.operation(id));
  }
  return resource.startsWith('station:')
      ? (
          'Station ${resource.substring('station:'.length)}',
          OoLinkTo.station(resource.substring('station:'.length)),
        )
      : (resource, null);
}

/// What Settings says on a deployment that does not serve Moneypenny.
const moneypennyOffNote =
    'Moneypenny is off on this deployment. Whoever runs its Universal Exports can turn her '
    'on (assistant in its unex record).';

/// Asks the gateway where a Mission for an Operation would run and shows the
/// reason for every Station, Theater or Agent it would not.
class PlacementPanel extends StatefulWidget {
  const PlacementPanel({required this.board, this.initialOperation, super.key});

  final MissionBoard board;
  final String? initialOperation;

  @override
  State<PlacementPanel> createState() => _PlacementPanelState();
}

class _PlacementPanelState extends State<PlacementPanel> {
  String? _operationId;
  Future<PlacementPreview>? _preview;

  @override
  void initState() {
    super.initState();
    if (widget.initialOperation case final operation?) {
      _operationId = operation;
      _preview = widget.board.loadPlacementPreview(operation);
    }
  }

  @override
  Widget build(BuildContext context) {
    final operations = widget.board.previewOperations;
    final selected = operations.contains(_operationId)
        ? _operationId
        : operations.firstOrNull;
    return Padding(
      padding: const EdgeInsets.fromLTRB(24, 8, 24, 8),
      child: Card(
        child: Padding(
          padding: const EdgeInsets.all(16),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                'PLACEMENT PREVIEW',
                style: Theme.of(context).textTheme.labelMedium?.copyWith(
                  letterSpacing: 2.4,
                  color: OoTokens.of(context).accent,
                ),
              ),
              const SizedBox(height: 10),
              Wrap(
                spacing: 12,
                crossAxisAlignment: WrapCrossAlignment.center,
                children: [
                  DropdownButton<String>(
                    value: selected,
                    items: [
                      for (final operation in operations)
                        DropdownMenuItem(
                          value: operation,
                          child: Text(OperationNames.of(operation)),
                        ),
                    ],
                    onChanged: (value) => setState(() {
                      _operationId = value;
                      _preview = null;
                    }),
                  ),
                  FilledButton.tonalIcon(
                    onPressed: selected == null
                        ? null
                        : () => setState(() {
                            _operationId = selected;
                            _preview = widget.board.loadPlacementPreview(
                              selected,
                            );
                          }),
                    icon: const Icon(Icons.alt_route),
                    label: const Text('Preview placement'),
                  ),
                ],
              ),
              if (_preview != null)
                FutureBuilder<PlacementPreview>(
                  future: _preview,
                  builder: (context, snapshot) {
                    if (snapshot.hasError) {
                      return const Padding(
                        padding: EdgeInsets.only(top: 10),
                        child: Text('The gateway could not preview placement.'),
                      );
                    }
                    final preview = snapshot.data;
                    if (preview == null) {
                      return const Padding(
                        padding: EdgeInsets.only(top: 10),
                        child: LinearProgressIndicator(),
                      );
                    }
                    return _PlacementResult(preview: preview);
                  },
                ),
            ],
          ),
        ),
      ),
    );
  }
}

class _PlacementResult extends StatelessWidget {
  const _PlacementResult({required this.preview});

  final PlacementPreview preview;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(top: 10),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          preview.choices.isEmpty
              ? 'No place can run this Operation now.'
              : 'Would run on, best first',
          style: Theme.of(context).textTheme.titleSmall,
        ),
        for (final choice in preview.choices)
          OoLinkLine([
            (choice.station, OoLinkTo.station(choice.station)),
            (choice.theater, OoLinkTo.theater(choice.station, choice.theater)),
            (
              choice.agent,
              OoLinkTo.agent(choice.agent, operation: preview.operationId),
            ),
            if (choice.mode != 'field') (choice.mode, null),
            ('score ${choice.score.toStringAsFixed(2)}', null),
          ], style: Theme.of(context).textTheme.bodyMedium),
        if (preview.rejections.isNotEmpty) ...[
          const SizedBox(height: 8),
          Text('Ruled out', style: Theme.of(context).textTheme.titleSmall),
          for (final rejection in preview.rejections)
            Wrap(
              children: [
                if (rejection.station case final station?)
                  OoLink(
                    '${rejection.subject}: ',
                    route: OoLinkTo.station(station),
                  )
                else
                  Text('${rejection.subject}: '),
                Text(rejection.reason),
              ],
            ),
        ],
        const SizedBox(height: 6),
        Text(
          'Policy from ${preview.policyStation}',
          style: Theme.of(context).textTheme.bodySmall,
        ),
      ],
    ),
  );
}
