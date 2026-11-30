import 'package:material_ui/material_ui.dart';

import '../main.dart';
import '../roster/record_editor.dart';
import '../roster/roster_page.dart';
import 'quartermaster_api.dart';

/// The Quartermaster pages' view of the app: the signed-in [board] and the one record editor.
class BoardQuartermaster implements QuartermasterApi {
  const BoardQuartermaster(this.board);

  final MissionBoard board;

  @override
  bool canRead(String kind) => board.canReadRecords(kind);

  @override
  bool canManage(String kind) => board.canManageRecords(kind);

  @override
  Future<List<QmRecord>> records(String kind) async {
    try {
      final read = await board.loadRoster(kind);
      return [
        for (final record in read.records)
          QmRecord(
            key: record.key,
            definition: record.definition,
            revision: record.revision,
          ),
      ];
    } on StateError catch (error) {
      throw QmRefused(error.message);
    }
  }

  @override
  Future<bool> edit(BuildContext context, String kind, String? key) async =>
      await showRecordEditor(
        context,
        board: board,
        kind: kind,
        recordKey: key,
      ) !=
      null;

  @override
  Future<bool> remove(
    BuildContext context,
    String kind,
    QmRecord record,
  ) async {
    try {
      return await confirmRemoveRecord(
            context,
            board: board,
            kind: kind,
            recordKey: record.key,
            revision: record.revision,
          ) !=
          null;
    } on RosterRefused catch (refused) {
      throw QmRefused(refused.reason);
    } on RosterChanged {
      throw const QmRefused(
        'Someone changed this record meanwhile; nothing was removed.',
      );
    }
  }

  @override
  Future<McpTools> listTools(String name) => board.listMcpTools(name);

  @override
  Future<List<OverlayStore>> overlayStores() => board.loadOverlayStores();
}
