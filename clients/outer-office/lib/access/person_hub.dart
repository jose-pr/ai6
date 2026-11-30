import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../audit/audit_page.dart';
import '../factors/second_factor_section.dart';
import '../keys/keys_section.dart';
import '../main.dart';
import '../reports/reports_page.dart';
import '../routes/oo_route.dart';
import '../shell/oo_freshness.dart' show ooRelativeTime;
import '../shell/oo_shell.dart' show OoPage;
import '../shell/operation_names.dart';
import '../theme/oo_icon.dart';
import '../theme/oo_theme.dart';
import '../widgets/oo_entity_hub.dart';
import 'access_api.dart';
import 'access_words.dart';
import 'operator_preferences.dart';

/// The route of a person's page: the signed-in person's own with no [person], else [person]'s
/// (`person:ID` or `account:NAME`, as the Accounts table names them), on [tab] when given.
OoRoute profileRoute({String? person, String? tab}) =>
    const OoRoute(OoPage.profile)
        .withField('person_id', person)
        .withField('tab', tab);

/// Whether [person], a route's `person_id`, is the signed-in person: none, their ID, or the
/// subject that names them.
bool isOwnPerson(MissionBoard board, String? person) {
  if (person == null) return true;
  final session = board.userSession;
  if (session == null) return false;
  return person == session.personId ||
      person == 'person:${session.personId}' ||
      person == 'account:${session.name}';
}

/// The tabs of a person's page this viewer may see, in order. Another person's page shows only
/// what the viewer's own access reads: permissions with `access.read`, keys with
/// `account.manage`, the audit trail with `audit.read`.
List<String> personHubTabs(MissionBoard board, {required bool own}) => [
  'overview',
  if (own || board.globalActions.contains('access.read')) 'permissions',
  if (own ? !board.demo : board.globalActions.contains('account.manage'))
    'keys',
  if (own && (board.canOpenCompartments)) 'compartments',
  if (own && board.moneypennyServed) 'memory',
  if (own) 'preferences',
  if (board.demo || board.canReadAudit) 'audit',
];

/// One person: groups, what they may do (with a tester), keys, compartments, what Moneypenny
/// keeps for them, preferences and their audit trail, each tab with an address of its own.
/// `#/profile` is the signed-in person's own.
class PersonHub extends StatelessWidget {
  const PersonHub({
    required this.board,
    required this.route,
    required this.onRoute,
    super.key,
  });

  final MissionBoard board;

  /// A profile route: `person_id` names another person, `tab` picks the tab.
  final OoRoute route;
  final ValueChanged<OoRoute> onRoute;

  @override
  Widget build(BuildContext context) {
    final person = route['person_id'];
    final own = isOwnPerson(board, person);
    final session = board.userSession;
    final id = own ? (session?.personId ?? 'preview-operator') : person!;
    final name = own
        ? (session?.displayName?.isNotEmpty == true
              ? session!.displayName!
              : (session?.name ?? 'Preview Operator'))
        : id.split(':').last;
    final tokens = OoTokens.of(context);
    final routeHere = route;
    final shown = personHubTabs(board, own: own);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        OoEntityHeader(
          breadcrumb: [
            if (own)
              const OoCrumb('Account')
            else ...[
              OoCrumb(
                'Accounts',
                onTap: () => onRoute(
                  const OoRoute(OoPage.access).withField('tab', 'accounts'),
                ),
              ),
              OoCrumb(name),
            ],
          ],
          icon: const OoIcon(OoIconName.settings),
          title: name,
          id: id == name ? null : id,
          chips: [
            if (own)
              for (final group in session?.groups ?? const <String>[])
                Chip(
                  key: ValueKey('hub-group-$group'),
                  avatar: Icon(
                    Icons.group_outlined,
                    size: 15,
                    color: tokens.accent,
                  ),
                  label: Text(group),
                  visualDensity: VisualDensity.compact,
                  side: BorderSide(color: tokens.accent),
                ),
          ],
          actions: [
            if (own && !board.demo)
              FilledButton.icon(
                key: const ValueKey('hub-sign-out'),
                style: ooDangerButton(tokens),
                onPressed: () => unawaited(board.logout()),
                icon: const Icon(Icons.logout),
                label: const Text('Sign out'),
              ),
          ],
        ),
        Expanded(
          child: OoHubTabs(
            selected: route['tab'],
            onSelect: (tab) => onRoute(routeHere.withField('tab', tab)),
            tabs: [
              for (final tab in shown)
                switch (tab) {
                  'overview' => OoHubTab(
                    tab,
                    'Overview',
                    PersonOverview(board: board, person: person, own: own),
                  ),
                  'permissions' => OoHubTab(
                    tab,
                    'Permissions',
                    PersonPermissions(board: board, person: person, own: own),
                  ),
                  'keys' => OoHubTab(
                    tab,
                    'API keys',
                    own
                        ? ListView(
                            padding: const EdgeInsets.all(24),
                            children: [
                              KeysSection(board: board),
                              const SizedBox(height: 18),
                              SecondFactorSection(board: board),
                            ],
                          )
                        : PersonKeys(board: board, person: id),
                  ),
                  'compartments' => OoHubTab(
                    tab,
                    'Compartments and covers',
                    PersonCompartments(board: board, onRoute: onRoute),
                  ),
                  'memory' => OoHubTab(
                    tab,
                    'Moneypenny memory and pages',
                    PersonMemory(board: board, onRoute: onRoute),
                  ),
                  'preferences' => OoHubTab(
                    tab,
                    'Preferences',
                    ListView(
                      padding: const EdgeInsets.all(24),
                      children: [OperatorPreferences(board: board)],
                    ),
                  ),
                  _ => OoHubTab(
                    tab,
                    'Audit trail',
                    AuditLogPage(
                      board: board,
                      route: const OoRoute(OoPage.audit)
                          .withField('actor', [id.split(':').last]),
                      onRoute: onRoute,
                    ),
                  ),
                },
            ],
          ),
        ),
      ],
    );
  }
}

/// A person's name, groups and, for the signed-in one, when their access ends. For another
/// person the groups come from the accounts the viewer may read.
class PersonOverview extends StatefulWidget {
  const PersonOverview({
    required this.board,
    required this.person,
    required this.own,
    super.key,
  });

  final MissionBoard board;
  final String? person;
  final bool own;

  @override
  State<PersonOverview> createState() => _PersonOverviewState();
}

class _PersonOverviewState extends State<PersonOverview> {
  Future<AccountEntry?>? _account;

  @override
  void initState() {
    super.initState();
    if (!widget.own) _account = _read();
  }

  Future<AccountEntry?> _read() async {
    final name = widget.person!.split(':').last;
    final accounts = await AccessApi(widget.board).accounts();
    return accounts.where((account) => account.name == name).firstOrNull;
  }

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    if (!widget.own) {
      return FutureBuilder<AccountEntry?>(
        future: _account,
        builder: (context, snapshot) {
          final account = snapshot.data;
          return ListView(
            padding: const EdgeInsets.all(24),
            children: [
              Text('Person ID: ${widget.person}'),
              const SizedBox(height: 8),
              if (snapshot.hasError)
                Text(
                  snapshot.error is AccessRefused
                      ? (snapshot.error! as AccessRefused).reason
                      : 'The accounts are not open to this account.',
                  style: TextStyle(color: tokens.muted),
                )
              else if (snapshot.connectionState != ConnectionState.done)
                const LinearProgressIndicator()
              else if (account == null)
                Text(
                  'No local account has this name; it is a person a directory knows.',
                  style: TextStyle(color: tokens.muted),
                )
              else ...[
                Text(account.disabled ? 'Account disabled' : 'Account enabled'),
                const SizedBox(height: 8),
                Wrap(
                  spacing: 6,
                  children: [
                    for (final group in account.groups)
                      Chip(label: Text(group)),
                    if (account.groups.isEmpty) const Text('no groups'),
                  ],
                ),
              ],
            ],
          );
        },
      );
    }
    final session = widget.board.userSession;
    if (session == null) {
      return const Padding(
        padding: EdgeInsets.all(24),
        child: Text('Demo data · no signed-in operator'),
      );
    }
    final expires = DateTime.fromMillisecondsSinceEpoch(
      (session.expiresAt * 1000).round(),
      isUtc: true,
    );
    return ListView(
      padding: const EdgeInsets.all(24),
      children: [
        Text('Person ID: ${session.personId}'),
        const SizedBox(height: 6),
        Text(
          'Access expires: ${expires.toLocal()} '
          '(${ooRelativeTime(session.expiresAt)})',
        ),
        const SizedBox(height: 14),
        Text('DIRECTORY GROUPS', style: ooSectionLabel(context)),
        const SizedBox(height: 6),
        if (session.groups.isEmpty)
          Text('None.', style: TextStyle(color: tokens.muted))
        else
          Wrap(
            spacing: 6,
            children: [
              for (final group in session.groups) Chip(label: Text(group)),
            ],
          ),
      ],
    );
  }
}

/// What a person may do: the signed-in person's actions in each Operation, Station and family,
/// and a tester that asks the gateway whether one action on one resource is allowed (needs
/// `access.read`).
class PersonPermissions extends StatefulWidget {
  const PersonPermissions({
    required this.board,
    required this.person,
    required this.own,
    super.key,
  });

  final MissionBoard board;
  final String? person;
  final bool own;

  @override
  State<PersonPermissions> createState() => _PersonPermissionsState();
}

class _PersonPermissionsState extends State<PersonPermissions> {
  final _action = TextEditingController();
  final _resource = TextEditingController(text: '*');
  String? _result;

  @override
  void dispose() {
    _action.dispose();
    _resource.dispose();
    super.dispose();
  }

  String get _subject {
    final id = widget.own
        ? widget.board.userSession?.personId ?? ''
        : widget.person!;
    return id.contains(':') ? id : 'person:$id';
  }

  Future<void> _run() async {
    try {
      final answer = await AccessApi(widget.board)
          .check(_subject, _action.text.trim(), _resource.text.trim());
      setState(
        () => _result = answer.allowed
            ? 'Allowed by ${answer.tier}, rule ${answer.ruleIndex}, '
                  'role ${answer.role}.'
            : 'Denied: no rule of any tier allows it.',
      );
    } on AccessRefused catch (error) {
      setState(() => _result = error.reason);
    }
  }

  @override
  Widget build(BuildContext context) {
    final session = widget.board.userSession;
    final tokens = OoTokens.of(context);
    return ListView(
      padding: const EdgeInsets.all(24),
      children: [
        if (widget.own) ...[
          Text('Your access by Operation', style: ooSectionLabel(context)),
          if (session == null || session.operations.isEmpty)
            const Padding(
              padding: EdgeInsets.only(top: 6),
              child: Text('No AI6 actions are granted.'),
            )
          else
            for (final operation in session.operations)
              Padding(
                padding: const EdgeInsets.only(top: 8),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      'Operation ${OperationNames.of(operation.operationId)}',
                    ),
                    OoAccessSummary(operation.actions),
                  ],
                ),
              ),
          if (session != null && session.stations.isNotEmpty) ...[
            const SizedBox(height: 14),
            Text('On Stations', style: ooSectionLabel(context)),
            for (final station in session.stations)
              Padding(
                padding: const EdgeInsets.only(top: 8),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text('Station ${station.stationId}'),
                    OoAccessSummary(station.actions),
                  ],
                ),
              ),
          ],
          if (session != null && session.globalActions.isNotEmpty) ...[
            const SizedBox(height: 14),
            Text('Across the deployment', style: ooSectionLabel(context)),
            const SizedBox(height: 6),
            OoAccessSummary(session.globalActions),
          ],
          const SizedBox(height: 24),
        ],
        Text('TEST AN ACTION', style: ooSectionLabel(context)),
        const SizedBox(height: 6),
        if (!widget.board.globalActions.contains('access.read') &&
            !widget.board.demo)
          Text(
            'Testing an action asks the access policy, which takes access.read.',
            style: TextStyle(color: tokens.muted),
          )
        else ...[
          Text(
            'Whether $_subject may do an action on a resource.',
            style: TextStyle(color: tokens.muted),
          ),
          TextField(
            key: const ValueKey('permission-action'),
            controller: _action,
            decoration: const InputDecoration(labelText: 'Action'),
          ),
          TextField(
            key: const ValueKey('permission-resource'),
            controller: _resource,
            decoration: const InputDecoration(labelText: 'Resource'),
          ),
          const SizedBox(height: 12),
          Align(
            alignment: Alignment.centerLeft,
            child: FilledButton(
              key: const ValueKey('permission-check'),
              onPressed: widget.board.demo ? null : _run,
              child: const Text('Check'),
            ),
          ),
          if (_result != null)
            Padding(
              padding: const EdgeInsets.only(top: 12),
              child: Text(_result!, key: const ValueKey('permission-result')),
            ),
        ],
      ],
    );
  }
}

/// Another person's keys, as an administrator with `account.manage` reads them: each key's
/// name, scopes and use, never its value.
class PersonKeys extends StatefulWidget {
  const PersonKeys({required this.board, required this.person, super.key});

  final MissionBoard board;

  /// The person's ID or subject (`person:ID`).
  final String person;

  @override
  State<PersonKeys> createState() => _PersonKeysState();
}

class _PersonKeysState extends State<PersonKeys> {
  late final Future<List<KeyView>> _keys = KeysApi(widget.board)
      .list(all: true);

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    final id = widget.person.split(':').last;
    return FutureBuilder<List<KeyView>>(
      future: _keys,
      builder: (context, snapshot) {
        if (snapshot.hasError) {
          return Padding(
            padding: const EdgeInsets.all(24),
            child: Text(
              snapshot.error is KeysRefused
                  ? (snapshot.error! as KeysRefused).reason
                  : 'The keys could not be read.',
            ),
          );
        }
        final keys = snapshot.data;
        if (keys == null) return const LinearProgressIndicator();
        final theirs = [
          for (final key in keys)
            if (key.ownerId == widget.person || key.ownerId == id) key,
        ];
        return ListView(
          padding: const EdgeInsets.all(24),
          children: [
            if (theirs.isEmpty)
              Text('No keys.', style: TextStyle(color: tokens.muted)),
            for (final key in theirs)
              ListTile(
                key: ValueKey('person-key-${key.id}'),
                contentPadding: EdgeInsets.zero,
                title: Text(key.name),
                subtitle: Text(
                  [
                    key.scopes.join(', '),
                    if (key.lastUsedAt case final used?)
                      'last used ${ooRelativeTime(used)}'
                    else
                      'never used',
                  ].join(' · '),
                ),
              ),
          ],
        );
      },
    );
  }
}

/// The compartments that give the signed-in person something in each Operation, and the way to
/// the page where covers and read-ins are managed.
class PersonCompartments extends StatelessWidget {
  const PersonCompartments({
    required this.board,
    required this.onRoute,
    super.key,
  });

  final MissionBoard board;
  final ValueChanged<OoRoute> onRoute;

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    final operations = [
      for (final operation in board.userSession?.operations ?? const [])
        if (operation.compartments.isNotEmpty) operation,
    ];
    return ListView(
      padding: const EdgeInsets.all(24),
      children: [
        if (operations.isEmpty)
          Text(
            'No compartment gives you anything in an Operation.',
            style: TextStyle(color: tokens.muted),
          ),
        for (final operation in operations)
          Padding(
            padding: const EdgeInsets.only(bottom: 10),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(OperationNames.of(operation.operationId)),
                Wrap(
                  spacing: 6,
                  children: [
                    for (final compartment in operation.compartments)
                      ActionChip(
                        label: Text(compartment),
                        onPressed: () => onRoute(
                          const OoRoute(OoPage.compartments)
                              .withField('compartment_id', compartment),
                        ),
                      ),
                  ],
                ),
              ],
            ),
          ),
        TextButton(
          key: const ValueKey('person-open-compartments'),
          onPressed: () => onRoute(const OoRoute(OoPage.compartments)),
          child: const Text('Manage compartments and covers'),
        ),
      ],
    );
  }
}

/// What Moneypenny keeps for the signed-in person (her memory Reports) and the pages she made.
class PersonMemory extends StatelessWidget {
  const PersonMemory({required this.board, required this.onRoute, super.key});

  final MissionBoard board;
  final ValueChanged<OoRoute> onRoute;

  @override
  Widget build(BuildContext context) => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      Padding(
        padding: const EdgeInsets.fromLTRB(24, 8, 24, 0),
        child: Align(
          alignment: Alignment.centerLeft,
          child: TextButton.icon(
            key: const ValueKey('person-her-pages'),
            onPressed: () => onRoute(const OoRoute(OoPage.pages)),
            icon: const Icon(Icons.article_outlined),
            label: const Text('Her pages'),
          ),
        ),
      ),
      Expanded(
        child: ReportsPage(
          board: board,
          route: const OoRoute(OoPage.reports)
              .withField('report_kind', ['memory']),
          onRoute: onRoute,
        ),
      ),
    ],
  );
}
