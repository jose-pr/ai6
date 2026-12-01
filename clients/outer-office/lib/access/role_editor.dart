import 'package:material_ui/material_ui.dart';

import '../forms/form_host.dart';
import 'access_api.dart';
import 'access_words.dart';

/// What the role editor returns.
@immutable
class RoleDraft {
  const RoleDraft(this.name, this.fields);

  final String name;
  final Map<String, Object?> fields;
}

/// Edits one role. Each action the person cannot give is greyed with the reason.
class RoleEditor extends StatefulWidget {
  const RoleEditor({
    required this.spec,
    required this.universe,
    required this.held,
    required this.operationScope,
    required this.cap,
    this.role,
    super.key,
  });

  /// A role being edited, or `null` for a new one.
  final AccessRole? role;
  final RecordFormSpec spec;

  /// Every action a role may list here.
  final List<String> universe;

  /// What the person holds.
  final Set<String> held;

  /// Whether this is an Operation's own role: Operation actions within [cap] only.
  final bool operationScope;
  final Set<String> cap;

  @override
  State<RoleEditor> createState() => _RoleEditorState();
}

class _RoleEditorState extends State<RoleEditor> {
  late final _model = widget.spec.model({
    ...?widget.role?.fields,
    'description': ?widget.role?.description,
    'name': widget.role?.name ?? '',
    'actions': widget.role?.actions ?? const <String>[],
  });
  late final _choices = FieldChoices(
    widget.universe,
    labels: accessActionLabels(widget.universe),
  );

  @override
  void dispose() {
    _model.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final existing = widget.role != null;
    return ListenableBuilder(
      listenable: _model,
      builder: (context, _) {
        final name = _model.text('name')?.trim() ?? '';
        final chosen = (_model.read('actions') as List).cast<String>();
        final blocks = <String, String>{};
        for (final action in widget.universe) {
          if (existing && chosen.contains(action)) continue;
          final reason = actionBlock(
            action,
            held: widget.held,
            operationScope: widget.operationScope,
            cap: widget.cap,
          );
          if (reason != null) blocks[action] = reason;
        }
        return AlertDialog(
          title: Text(existing ? 'Edit ${widget.role!.name}' : 'New role'),
          content: SizedBox(
            width: 560,
            child: SingleChildScrollView(
              child: OoFormView(
                model: _model,
                choicesFor: (format) =>
                    format == 'access:actions' ? _choices : null,
                unavailable: {
                  if (existing)
                    'name': 'The name of an existing role cannot be changed.',
                },
                unavailableChoices: {'actions': blocks},
              ),
            ),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context),
              child: const Text('Cancel'),
            ),
            FilledButton(
              onPressed:
                  chosen.isEmpty || name.isEmpty || _model.issues.isNotEmpty
                  ? null
                  : () => Navigator.pop(
                      context,
                      RoleDraft(name, {
                        ...(_model.value()..remove('name')),
                        'actions': widget.universe
                            .where(chosen.contains)
                            .toList(),
                      }),
                    ),
              child: const Text('Save'),
            ),
          ],
        );
      },
    );
  }
}
