import 'package:material_ui/material_ui.dart';

import '../forms/form_host.dart';
import 'config_format.dart';
import 'oo_config.dart';
import 'oo_schema.dart';

/// `[oo]` as a form, from its declaration. Desktop saves to its file and web saves to the
/// signed-in person's record. Settings apply at the next start.
class OoSettingsSection extends StatefulWidget {
  const OoSettingsSection({
    required this.read,
    this.write,
    this.path,
    super.key,
  }) : loadPreferences = null,
       savePreferences = null;

  const OoSettingsSection.web({
    required Future<Map<String, Object?>> Function() load,
    required Future<void> Function(Map<String, Object?>) save,
    super.key,
  }) : read = null,
       write = null,
       path = null,
       loadPreferences = load,
       savePreferences = save;

  /// The current `ai6.cfg` text, `null` when there is none.
  final String? Function()? read;

  /// Replaces the `ai6.cfg` text; `null` where it cannot be changed from here.
  final Future<void> Function(String text)? write;

  /// Where `ai6.cfg` is.
  final String? path;

  final Future<Map<String, Object?>> Function()? loadPreferences;
  final Future<void> Function(Map<String, Object?>)? savePreferences;

  @override
  State<OoSettingsSection> createState() => _OoSettingsSectionState();
}

class _OoSettingsSectionState extends State<OoSettingsSection> {
  FormModel? _model;
  Map<String, String> _problems = const {};
  String? _message;
  bool _loading = false;
  bool _saving = false;

  Future<void> _open() async {
    if (_model != null || _loading) return;
    setState(() {
      _loading = true;
      _message = null;
    });
    try {
      final load = widget.loadPreferences;
      final text = widget.read?.call();
      final oo = load != null
          ? await load()
          : text == null
          ? null
          : readConfig(text, path: widget.path)['oo'];
      if (!mounted) return;
      final model = ooFormModel(
        schema: OoSchema.schema,
        form: OoSchema.form,
        value: oo is Map ? oo.cast<String, Object?>() : const {},
      );
      setState(() => _model = model);
    } on Object catch (error) {
      if (mounted) {
        setState(() => _message = 'These settings cannot be shown: $error');
      }
    } finally {
      if (mounted) setState(() => _loading = false);
    }
  }

  @override
  void dispose() {
    _model?.close();
    super.dispose();
  }

  Future<void> _save(FormModel model) async {
    final problems = <String, String>{};
    final value = model.value(issues: problems);
    if (problems.isNotEmpty) {
      setState(() => _problems = problems);
      return;
    }
    setState(() {
      _problems = const {};
      _saving = true;
      _message = null;
    });
    String message;
    try {
      final settings = OoSchema.withoutDefaults(value);
      if (widget.savePreferences case final save?) {
        settings.remove('assets');
        await save(settings);
        message = 'Saved. Reload Outer Office to apply your settings.';
      } else {
        final text = withOoSettings(
          widget.read?.call() ?? '',
          settings,
          path: widget.path,
        );
        OoConfig.parse(text, path: widget.path);
        await widget.write!(text);
        message = 'Saved. Outer Office uses it from its next start.';
      }
    } on FormatException catch (error) {
      message = 'Not saved: ${error.message}';
    } on Object catch (error) {
      message = 'Not saved: $error';
    }
    if (!mounted) return;
    setState(() {
      _saving = false;
      _message = message;
    });
  }

  @override
  Widget build(BuildContext context) {
    final model = _model;
    final web = widget.savePreferences != null;
    final writable = web || widget.write != null;
    return ExpansionTile(
      tilePadding: EdgeInsets.zero,
      title: const Text('Outer Office settings'),
      subtitle: Text(
        web
            ? 'Saved to your account.'
            : writable
            ? 'Defaults of this app, kept in ai6.cfg.'
            : "Set by this deployment's ai6.cfg.",
      ),
      onExpansionChanged: (open) {
        if (open) _open();
      },
      children: [
        if (_loading) const LinearProgressIndicator(),
        if (model != null)
          OoFormView(
            key: ObjectKey(model),
            model: model,
            problems: _problems,
            enabled: writable && !_saving,
            unavailable: web
                ? const {'assets.cdn': 'Set by the deployment before sign-in.'}
                : const {},
          ),
        if (_message case final message?)
          Padding(
            padding: const EdgeInsets.symmetric(vertical: 8),
            child: Text(message),
          ),
        if (web && !_loading && model == null && _message != null)
          TextButton(onPressed: _open, child: const Text('Retry')),
        if (model != null && writable)
          Align(
            alignment: Alignment.centerRight,
            child: FilledButton(
              onPressed: _saving ? null : () => _save(model),
              child: const Text('Save settings'),
            ),
          ),
      ],
    );
  }
}
