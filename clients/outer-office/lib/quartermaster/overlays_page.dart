import 'package:material_ui/material_ui.dart';

import 'qm_record_list.dart';
import 'quartermaster_api.dart';

/// What the overlays' cards refer to.
class _OverlayContext {
  const _OverlayContext(this.loadouts, this.operations, this.stores);

  final List<QmRecord> loadouts;
  final List<QmRecord> operations;
  final List<OverlayStore> stores;
}

/// The overlays: where each comes from, its pin, the loadouts and Operations that issue it, and
/// what each Station fetched of it (digest, skills, `bin/`, Python).
class OverlaysPage extends StatelessWidget {
  const OverlaysPage({required this.api, this.focus, this.onFocus, super.key});

  final QuartermasterApi api;
  final String? focus;
  final ValueChanged<String?>? onFocus;

  static Future<List<QmRecord>> _records(
    QuartermasterApi api,
    String kind,
  ) async {
    try {
      return api.canRead(kind) ? await api.records(kind) : const [];
    } on Object {
      return const [];
    }
  }

  @override
  Widget build(BuildContext context) => QmRecordList<_OverlayContext>(
    api: api,
    kind: 'overlays',
    noun: 'overlay',
    plural: 'Overlays',
    focus: focus,
    onFocus: onFocus,
    loadExtra: (api) async {
      List<OverlayStore> stores;
      try {
        stores = await api.overlayStores();
      } on Object {
        stores = const [];
      }
      return _OverlayContext(
        await _records(api, 'loadouts'),
        await _records(api, 'operations'),
        stores,
      );
    },
    details: (context, record, known) {
      final loadouts = [
        for (final loadout in known?.loadouts ?? const <QmRecord>[])
          if (loadout.list('overlays').contains(record.key)) loadout.key,
      ];
      final operations = [
        for (final operation in known?.operations ?? const <QmRecord>[])
          if (operation.list('overlays').contains(record.key)) operation.key,
      ];
      final fetched = [
        for (final store in known?.stores ?? const <OverlayStore>[])
          for (final overlay in store.overlays)
            if (overlay.name == record.key) (store.station, overlay),
      ];
      final fromSource = record.text('source') != null;
      final held = {
        for (final (_, overlay) in fetched) ...overlay.skills,
      }.toList()..sort();
      return Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        spacing: 4,
        children: [
          QmLine(
            fromSource ? 'Source' : 'Path',
            record.text('source') ?? record.text('path') ?? 'unset',
          ),
          QmLine('Pin', record.text('pin') ?? 'none (unpinned)'),
          QmLine(
            'Secrets to fetch it (names only)',
            qmNames(record.list('secrets')),
          ),
          QmLine('Issued by loadouts', qmNames(loadouts)),
          QmLine('Issued by Operations', qmNames(operations)),
          if (fetched.isEmpty)
            const Text('No Station has fetched it yet.')
          else ...[
            QmLine('Skills', qmNames(held)),
            QmLine(
              'Holds',
              [
                if (fetched.any((entry) => entry.$2.hasBin)) 'bin/',
                if (fetched.any((entry) => entry.$2.hasPython)) 'Python',
                if (!fetched.any(
                  (entry) => entry.$2.hasBin || entry.$2.hasPython,
                ))
                  'text only',
              ].join(', '),
            ),
            for (final (station, overlay) in fetched)
              QmLine(
                'Station $station',
                overlay.commit == null
                    ? overlay.digest
                    : '${overlay.digest} at ${overlay.commit}',
              ),
          ],
        ],
      );
    },
  );
}
