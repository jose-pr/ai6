import 'package:flutter/foundation.dart';

import '../access/person_hub.dart' show profileRoute;
import '../held/held_briefs_page.dart' show revealInvisible;
import '../main.dart';
import '../routes/oo_record_home.dart';
import '../routes/oo_route.dart';
import '../theme/oo_icon.dart';
import 'oo_link.dart';
import 'oo_search.dart';
import 'oo_shell.dart';
import 'operation_names.dart';

/// The app's destinations and commands. Every route uses the shell's available
/// pages and the same record and Operation permissions as its controls.
Iterable<OoSearchEntry> boardSearch({
  required MissionBoard board,
  required List<OoPage> pages,
  required ValueChanged<OoRoute> open,
  required ValueChanged<String> previewPlacement,
  required VoidCallback? askMoneypenny,
}) sync* {
  OoSearchEntry link(
    OoSearchGroup group,
    String title,
    String detail,
    OoRoute route, {
    String keywords = '',
    OoIconName? icon,
  }) => OoSearchEntry(
    group,
    icon ?? route.page.iconName,
    revealInvisible(title),
    revealInvisible(detail),
    () => open(route),
    keywords: keywords,
  );

  final permitted = pages.toSet();
  final ordered = {
    for (final (_, group) in OoRailGroup.of(pages)) ...group,
    ...pages,
  };
  for (final page in ordered) {
    yield link(
      OoSearchGroup.pages,
      page.label,
      '',
      OoRoute(page),
      keywords: page.id,
    );
  }
  for (final home in OoRecordHome.values) {
    if (permitted.contains(home.page) && board.canReadRecords(home.kind)) {
      yield link(
        OoSearchGroup.settings,
        home.label,
        home.page.label,
        home.route(),
        keywords: home.kind,
      );
    }
  }

  const entity = OoSearchGroup.entities;
  String operationName(String id) => 'Operation ${OperationNames.of(id)}';
  if (permitted.contains(OoPage.operations)) {
    for (final operation
        in board.userSession?.operations ?? const <UserOperationAccess>[]) {
      final id = operation.operationId;
      yield link(
        entity,
        operationName(id),
        id,
        OoLinkTo.operation(id),
        keywords: id,
      );
    }
  }
  if (permitted.contains(OoPage.missions)) {
    for (final mission in board.missionGroups()) {
      final operation = mission.operationId;
      final id = mission.missionId;
      final handle = board.handleOf(operation, id);
      final brief = board.missionBrief(operation, id);
      yield link(
        entity,
        'Mission $handle',
        [?brief?.name, operationName(operation), mission.state].join(' · '),
        OoLinkTo.mission(operation, id),
        keywords: [
          handle,
          id,
          ?brief?.sourceIssue,
          ...board.loadedIssueKeys(operation, id),
        ].join(' '),
      );
    }
  }
  if (permitted.contains(OoPage.runs)) {
    for (final run in board.runs) {
      yield link(
        entity,
        'Run ${run.runId}',
        'Mission ${board.handleOf(run.operationId, run.missionId)} · ${run.state ?? 'working'}',
        OoLinkTo.run(run.operationId, run.runId),
        keywords: run.runId,
      );
    }
  }
  if (permitted.contains(OoPage.stations)) {
    for (final station in board.stationBoard.stations) {
      final id = station.stationId;
      yield link(
        entity,
        'Station $id',
        station.healthy ? 'online' : 'dark',
        OoLinkTo.station(id),
        keywords: id,
      );
      if (!permitted.contains(OoPage.theaters)) continue;
      for (final theater in station.theaters) {
        yield link(
          entity,
          'Theater ${theater.id}',
          'Station $id · ${theater.description}',
          OoLinkTo.theater(id, theater.id),
          keywords: theater.id,
          icon: OoIconName.theaters,
        );
      }
    }
  }
  if (permitted.contains(OoPage.agents)) {
    for (final (operation, agent) in board.loadedAgents) {
      yield link(
        entity,
        'Agent ${agent.agent}',
        operationName(operation),
        OoLinkTo.agent(agent.agent, operation: operation),
        keywords: agent.agent,
      );
    }
  }
  if (permitted.contains(OoPage.charges)) {
    for (final charge in board.loadedCharges) {
      yield link(
        entity,
        'Charge of ${charge.title}',
        charge.state,
        OoLinkTo.charge(charge.scope),
        keywords: charge.scope,
      );
    }
  }
  if (permitted.contains(OoPage.reports)) {
    for (final report in board.loadedReports) {
      yield link(
        entity,
        report.title ?? 'Report ${report.id}',
        [report.kind ?? 'Report', report.scope].join(' · '),
        OoLinkTo.report(report.id),
        keywords: report.id,
      );
    }
  }

  const action = OoSearchGroup.actions;
  if (permitted.contains(OoPage.newMission)) {
    for (final operation in board.proposalOperations) {
      yield link(
        action,
        'New Mission in ${operationName(operation)}',
        '',
        OoRoute(OoPage.newMission).withField('operation_id', operation),
        keywords: operation,
      );
    }
  }
  for (final operation in board.previewOperations) {
    yield OoSearchEntry(
      action,
      OoIconName.theaters,
      'Preview placement in ${revealInvisible(operationName(operation))}',
      '',
      () => previewPlacement(operation),
      keywords: operation,
    );
  }
  if (askMoneypenny != null) {
    yield OoSearchEntry(
      action,
      OoIconName.moneypenny,
      'Ask Moneypenny',
      '',
      askMoneypenny,
    );
  }
  if (permitted.contains(OoPage.profile)) {
    yield link(action, 'Switch theme', '', profileRoute(tab: 'preferences'));
  }
  yield OoSearchEntry(
    action,
    OoIconName.overview,
    'Refresh',
    '',
    board.refresh,
  );
}
