import 'package:flutter/foundation.dart' show kIsWeb;
import 'package:material_ui/material_ui.dart';

import '../main.dart';
import '../settings/connection_settings.dart';
import '../settings/oo_config_file.dart';
import '../settings/oo_settings_section.dart';
import '../theme/oo_appearance.dart';
import '../theme/oo_tokens.dart';

/// The appearance choices, applied and stored at once, and the note that says Moneypenny is off
/// on a deployment that does not serve her.
class OperatorAppearance extends StatelessWidget {
  const OperatorAppearance({required this.board, super.key});

  final MissionBoard board;

  @override
  Widget build(BuildContext context) => Column(
    mainAxisSize: MainAxisSize.min,
    crossAxisAlignment: CrossAxisAlignment.start,
    children: [
      OoAppearanceChooser(
        themeId: board.themeId,
        backdrop: board.backdrop,
        onTheme: board.setThemeId,
        onBackdrop: board.setBackdrop,
      ),
      if (board.userSession != null && !board.moneypennyServed) ...[
        const SizedBox(height: 18),
        Text(
          moneypennyOffNote,
          style: Theme.of(context).textTheme.bodySmall
              ?.copyWith(color: OoTokens.of(context).muted),
        ),
      ],
    ],
  );
}

/// What a person sets for themself: the appearance, the connection to the gateway (desktop) and
/// Outer Office's own `[oo]` settings.
class OperatorPreferences extends StatelessWidget {
  const OperatorPreferences({required this.board, super.key});

  final MissionBoard board;

  @override
  Widget build(BuildContext context) => Column(
    crossAxisAlignment: CrossAxisAlignment.start,
    children: [
      OperatorAppearance(board: board),
      if (!kIsWeb && board.webConfig == null && !board.demo) ...[
        const SizedBox(height: 18),
        ConnectionSettings(),
      ],
      if (!board.demo) ...[
        const SizedBox(height: 18),
        board.webConfig != null
            ? OoSettingsSection.web(
                key: ValueKey(board.userSession?.personId),
                load: board.loadOoPreferences,
                save: board.saveOoPreferences,
              )
            : OoSettingsSection(
                read: readDesktopConfig,
                write: writeDesktopConfig,
                path: desktopConfigPath(),
              ),
      ],
    ],
  );
}
