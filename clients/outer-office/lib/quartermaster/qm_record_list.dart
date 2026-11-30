import 'dart:async';

import 'package:material_ui/material_ui.dart';

import 'quartermaster_api.dart';

/// The records of one kind as cards: each with what [details] draws under its key, and, for a
/// person who may manage the kind, Add, Edit and Remove through the app's one record editor.
///
/// [loadExtra] reads what the cards refer to (the loadouts that issue a server, say) once per
/// load; [details] receives it. A [focus] narrows the list to that key.
class QmRecordList<E> extends StatefulWidget {
  const QmRecordList({
    required this.api,
    required this.kind,
    required this.noun,
    required this.plural,
    required this.details,
    this.loadExtra,
    this.actions,
    this.focus,
    this.onFocus,
    super.key,
  });

  final QuartermasterApi api;

  /// The roster kind: `loadouts`, `mcps` or `overlays`.
  final String kind;

  /// What one record is called: `loadout`.
  final String noun;

  /// What the records are called: `Loadouts`.
  final String plural;
  final Future<E> Function(QuartermasterApi api)? loadExtra;
  final Widget Function(BuildContext context, QmRecord record, E? extra)
  details;

  /// Buttons beside Edit and Remove.
  final List<Widget> Function(BuildContext context, QmRecord record)? actions;
  final String? focus;
  final ValueChanged<String?>? onFocus;

  @override
  State<QmRecordList<E>> createState() => _QmRecordListState<E>();
}

class _QmRecordListState<E> extends State<QmRecordList<E>> {
  List<QmRecord>? _records;
  E? _extra;
  String? _error;
  bool _loading = false;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  Future<void> _load() async {
    if (!widget.api.canRead(widget.kind)) {
      setState(
        () => _error = 'This account may not read the ${widget.plural}.',
      );
      return;
    }
    setState(() => _loading = true);
    try {
      final records = await widget.api.records(widget.kind);
      E? extra;
      if (widget.loadExtra case final load?) {
        try {
          extra = await load(widget.api);
        } on Object {
          extra = null;
        }
      }
      if (!mounted) return;
      setState(() {
        _records = records;
        _extra = extra;
        _error = null;
      });
    } on Object catch (error) {
      if (mounted) setState(() => _error = '$error');
    } finally {
      if (mounted) setState(() => _loading = false);
    }
  }

  void _say(String text) =>
      ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(text)));

  Future<void> _edit(String? key) async {
    try {
      if (await widget.api.edit(context, widget.kind, key) && mounted) {
        _say('Saved; each Station takes it up at its next poll.');
        await _load();
      }
    } on QmRefused catch (refused) {
      if (mounted) _say('Refused: ${refused.message}');
    }
  }

  Future<void> _remove(QmRecord record) async {
    try {
      if (await widget.api.remove(context, widget.kind, record) && mounted) {
        _say('Removed ${record.key}.');
        await _load();
      }
    } on QmRefused catch (refused) {
      if (mounted) _say('Refused: ${refused.message}');
    }
  }

  @override
  Widget build(BuildContext context) {
    final records = _records;
    final canManage = widget.api.canManage(widget.kind);
    final shown = [
      for (final record in records ?? const <QmRecord>[])
        if (widget.focus == null || record.key == widget.focus) record,
    ];
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(24, 16, 24, 8),
          child: Wrap(
            spacing: 16,
            runSpacing: 8,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: [
              IconButton(
                tooltip: 'Refresh the ${widget.plural}',
                onPressed: () => unawaited(_load()),
                icon: const Icon(Icons.refresh),
              ),
              if (widget.focus != null && widget.onFocus != null)
                TextButton(
                  onPressed: () => widget.onFocus!(null),
                  child: Text('All ${widget.plural}'),
                ),
              if (canManage)
                FilledButton.icon(
                  onPressed: () => unawaited(_edit(null)),
                  icon: const Icon(Icons.add),
                  label: Text('Add ${widget.noun}'),
                ),
            ],
          ),
        ),
        if (_error case final error?)
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 24),
            child: Text(error),
          ),
        Expanded(
          child: records == null
              ? Center(
                  child: _loading
                      ? const CircularProgressIndicator()
                      : const SizedBox.shrink(),
                )
              : shown.isEmpty
              ? Center(
                  child: Text(
                    widget.focus == null
                        ? 'No ${widget.plural} are recorded.'
                        : 'No ${widget.noun} is keyed ${widget.focus}.',
                  ),
                )
              : ListView(
                  padding: const EdgeInsets.fromLTRB(16, 8, 16, 24),
                  children: [
                    for (final record in shown)
                      Card(
                        child: Padding(
                          padding: const EdgeInsets.all(12),
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            spacing: 6,
                            children: [
                              Wrap(
                                alignment: WrapAlignment.spaceBetween,
                                crossAxisAlignment: WrapCrossAlignment.center,
                                children: [
                                  Semantics(
                                    header: true,
                                    child: Text(
                                      record.key,
                                      style: Theme.of(context)
                                          .textTheme
                                          .titleMedium,
                                    ),
                                  ),
                                  Wrap(
                                    crossAxisAlignment:
                                        WrapCrossAlignment.center,
                                    children: [
                                      ...?widget.actions?.call(context, record),
                                      if (canManage) ...[
                                        IconButton(
                                          tooltip: 'Edit ${record.key}',
                                          onPressed: () =>
                                              unawaited(_edit(record.key)),
                                          icon: const Icon(Icons.edit_outlined),
                                        ),
                                        IconButton(
                                          tooltip: 'Remove ${record.key}',
                                          onPressed: () =>
                                              unawaited(_remove(record)),
                                          icon: const Icon(
                                            Icons.delete_outline,
                                          ),
                                        ),
                                      ],
                                    ],
                                  ),
                                ],
                              ),
                              widget.details(context, record, _extra),
                            ],
                          ),
                        ),
                      ),
                  ],
                ),
        ),
      ],
    );
  }
}

/// A `label: value` line, the value plain text; nothing when [value] is empty.
class QmLine extends StatelessWidget {
  const QmLine(this.label, this.value, {super.key});

  final String label;
  final String value;

  @override
  Widget build(BuildContext context) => value.isEmpty
      ? const SizedBox.shrink()
      : Text.rich(
          TextSpan(
            children: [
              TextSpan(
                text: '$label: ',
                style: const TextStyle(fontWeight: FontWeight.w600),
              ),
              TextSpan(text: value),
            ],
          ),
        );
}

/// [items] joined, or "none".
String qmNames(Iterable<String> items) =>
    items.isEmpty ? 'none' : items.join(', ');
