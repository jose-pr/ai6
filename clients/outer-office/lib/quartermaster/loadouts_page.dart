import 'package:material_ui/material_ui.dart';

import 'qm_record_list.dart';
import 'quartermaster_api.dart';

/// The loadouts: what each Agent's Runs are issued, by name. Secrets show as names only.
class LoadoutsPage extends StatelessWidget {
  const LoadoutsPage({required this.api, this.focus, this.onFocus, super.key});

  final QuartermasterApi api;
  final String? focus;
  final ValueChanged<String?>? onFocus;

  @override
  Widget build(BuildContext context) => QmRecordList<void>(
    api: api,
    kind: 'loadouts',
    noun: 'loadout',
    plural: 'Loadouts',
    focus: focus,
    onFocus: onFocus,
    details: (context, record, _) => Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        QmLine('Agent', record.key),
        QmLine('Sandbox', record.text('sandbox') ?? 'none'),
        QmLine('MCP servers', qmNames(record.list('mcp'))),
        QmLine('Overlays', qmNames(record.list('overlays'))),
        QmLine('Secrets (names only)', qmNames(record.list('secrets'))),
      ],
    ),
  );
}
