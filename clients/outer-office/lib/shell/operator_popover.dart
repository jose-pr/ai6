import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../access/operator_preferences.dart';
import '../main.dart';
import '../theme/oo_theme.dart';

/// The small panel the account chip opens: who is signed in, their groups, the appearance, a way
/// to their account page and Sign out. Everything else about a person is on that page.
///
/// [onOpenAccount] opens `#/profile`; the panel closes first.
Future<void> showOperatorPopover(
  BuildContext context,
  MissionBoard board, {
  required VoidCallback onOpenAccount,
}) => showGeneralDialog<void>(
  context: context,
  barrierDismissible: true,
  barrierLabel: 'Close the account panel',
  barrierColor: const Color(0x33000000),
  pageBuilder: (dialogContext, _, _) => SafeArea(
    child: Align(
      alignment: Alignment.topRight,
      child: Padding(
        padding: const EdgeInsets.fromLTRB(12, 56, 12, 12),
        child: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 360, maxHeight: 560),
          child: Material(
            key: const ValueKey('operator-popover'),
            elevation: 8,
            borderRadius: BorderRadius.circular(12),
            color: OoTokens.of(dialogContext).surface,
            child: SingleChildScrollView(
              padding: const EdgeInsets.all(16),
              child: AnimatedBuilder(
                animation: board,
                builder: (context, _) => _PopoverBody(
                  board: board,
                  onOpenAccount: () {
                    Navigator.pop(dialogContext);
                    onOpenAccount();
                  },
                  onSignOut: () {
                    Navigator.pop(dialogContext);
                    unawaited(board.logout());
                  },
                ),
              ),
            ),
          ),
        ),
      ),
    ),
  ),
);

class _PopoverBody extends StatelessWidget {
  const _PopoverBody({
    required this.board,
    required this.onOpenAccount,
    required this.onSignOut,
  });

  final MissionBoard board;
  final VoidCallback onOpenAccount;
  final VoidCallback onSignOut;

  @override
  Widget build(BuildContext context) {
    final account = board.userSession;
    final tokens = OoTokens.of(context);
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (board.demo || account == null)
          const Text('Demo data · no signed-in operator')
        else ...[
          Text(
            account.displayName?.isNotEmpty == true
                ? account.displayName!
                : account.name,
            style: Theme.of(context).textTheme.titleMedium,
          ),
          Text(
            account.personId,
            style: TextStyle(color: tokens.muted, fontSize: 12),
          ),
          if (account.groups.isNotEmpty) ...[
            const SizedBox(height: 8),
            Wrap(
              spacing: 6,
              children: [
                for (final group in account.groups)
                  Chip(
                    label: Text(group),
                    visualDensity: VisualDensity.compact,
                  ),
              ],
            ),
          ],
        ],
        const SizedBox(height: 14),
        Wrap(
          spacing: 8,
          runSpacing: 8,
          children: [
            OutlinedButton.icon(
              key: const ValueKey('operator-open-account'),
              onPressed: onOpenAccount,
              icon: const Icon(Icons.person_outline),
              label: const Text('Open my account'),
            ),
            if (!board.demo)
              FilledButton.icon(
                style: ooDangerButton(tokens),
                onPressed: onSignOut,
                icon: const Icon(Icons.logout),
                label: const Text('Sign out'),
              ),
          ],
        ),
        const SizedBox(height: 14),
        OperatorAppearance(board: board),
      ],
    );
  }
}
