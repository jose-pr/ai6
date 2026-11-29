import 'package:flutter/services.dart' show Clipboard, ClipboardData;
import 'package:material_ui/material_ui.dart';

import '../routes/oo_filters.dart' show OoTabs;
import '../theme/oo_tokens.dart';

/// One step of an entity's breadcrumb: where it leads, or `null` for the current page.
@immutable
class OoCrumb {
  const OoCrumb(this.label, {this.onTap});

  final String label;
  final VoidCallback? onTap;
}

/// The head of an entity's hub page: a breadcrumb, the entity's name, its ID as a chip that
/// copies it, status [chips] and quick [actions].
///
/// Self-contained on purpose: it takes values and callbacks only, so the framework can adopt it.
class OoEntityHeader extends StatelessWidget {
  const OoEntityHeader({
    required this.breadcrumb,
    required this.title,
    this.id,
    this.icon,
    this.chips = const [],
    this.actions = const [],
    super.key,
  });

  final List<OoCrumb> breadcrumb;

  /// The entity's name, as a person reads it.
  final String title;

  /// The entity's identifier, shown as a chip that copies it; omitted when it is the [title].
  final String? id;
  final Widget? icon;

  /// Status chips: online, Headquarters, configuration status.
  final List<Widget> chips;

  /// Quick actions, at the end of the title's row.
  final List<Widget> actions;

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    final text = Theme.of(context).textTheme;
    return Padding(
      padding: const EdgeInsets.fromLTRB(24, 12, 24, 8),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          if (breadcrumb.isNotEmpty)
            Wrap(
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                for (var at = 0; at < breadcrumb.length; at++) ...[
                  if (at > 0)
                    Icon(Icons.chevron_right, size: 16, color: tokens.muted),
                  if (breadcrumb[at].onTap case final onTap?)
                    TextButton(
                      key: ValueKey('crumb-${breadcrumb[at].label}'),
                      onPressed: onTap,
                      style: TextButton.styleFrom(
                        visualDensity: VisualDensity.compact,
                        padding: const EdgeInsets.symmetric(horizontal: 6),
                      ),
                      child: Text(breadcrumb[at].label),
                    )
                  else
                    Padding(
                      padding: const EdgeInsets.symmetric(horizontal: 6),
                      child: Text(
                        breadcrumb[at].label,
                        style: text.bodySmall?.copyWith(color: tokens.muted),
                      ),
                    ),
                ],
              ],
            ),
          Wrap(
            spacing: 10,
            runSpacing: 6,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: [
              if (icon case final icon?)
                IconTheme.merge(
                  data: IconThemeData(color: tokens.accent, size: 22),
                  child: icon,
                ),
              Semantics(
                header: true,
                child: Text(title, style: text.titleLarge),
              ),
              if (id case final id?) _CopyChip(id),
              ...chips,
              ...actions,
            ],
          ),
        ],
      ),
    );
  }
}

class _CopyChip extends StatelessWidget {
  const _CopyChip(this.id);

  final String id;

  @override
  Widget build(BuildContext context) => ActionChip(
    key: const ValueKey('hub-id'),
    avatar: const Icon(Icons.copy, size: 14),
    label: Text(id),
    tooltip: 'Copy the ID',
    visualDensity: VisualDensity.compact,
    onPressed: () async {
      await Clipboard.setData(ClipboardData(text: id));
      if (!context.mounted) return;
      ScaffoldMessenger.maybeOf(context)
          ?.showSnackBar(SnackBar(content: Text('Copied $id')));
    },
  );
}

/// One tab of a hub: the `tab=` word in its route, its label and its body.
@immutable
class OoHubTab {
  const OoHubTab(this.id, this.label, this.body);

  final String id;
  final String label;
  final Widget body;
}

/// A hub's tabs. [selected] is the route's `tab=` word (the first tab when it is `null` or not
/// among [tabs]); a person's pick goes to [onSelect], which writes it to the route, so each tab
/// has its own address and Back lands on the tab before.
class OoHubTabs extends StatelessWidget {
  const OoHubTabs({
    required this.tabs,
    required this.onSelect,
    this.selected,
    this.empty = 'Nothing here is open to this account.',
    super.key,
  });

  final List<OoHubTab> tabs;
  final String? selected;
  final ValueChanged<String> onSelect;

  /// What shows when [tabs] is empty.
  final String empty;

  @override
  Widget build(BuildContext context) => OoTabs(
    empty: empty,
    selected: selected,
    onSelect: onSelect,
    tabs: [for (final tab in tabs) (tab.id, tab.label, tab.body)],
  );
}

/// A list and the hub of the entity picked in it.
///
/// From [sideBySideWidth] the list stands on the left and the hub (or [placeholder]) on the
/// right. Below it there is one view at a time: the hub when [detail] is given, else the list.
/// What decides is the entity in the route, so Back from a hub returns to the list.
class OoMasterDetail extends StatelessWidget {
  const OoMasterDetail({
    required this.list,
    required this.detail,
    this.placeholder = 'Pick one to open it.',
    this.listWidth = 360,
    super.key,
  });

  /// The width the page is given, from which the two sit side by side. The page's own width,
  /// not the window's: the rail and a docked chat take part of the window.
  static const double sideBySideWidth = 960;

  final Widget list;

  /// The picked entity's hub; `null` when none is picked.
  final Widget? detail;
  final String placeholder;
  final double listWidth;

  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, box) {
      if (box.maxWidth < sideBySideWidth) return detail ?? list;
      final tokens = OoTokens.of(context);
      return Row(
        children: [
          SizedBox(
            key: const ValueKey('master'),
            width: listWidth,
            child: list,
          ),
          VerticalDivider(width: 1, color: tokens.border),
          Expanded(
            key: const ValueKey('detail'),
            child:
                detail ??
                Center(
                  child: Text(
                    placeholder,
                    style: TextStyle(color: tokens.muted),
                  ),
                ),
          ),
        ],
      );
    },
  );
}

/// Tabs inside a hub's tab, for what the hub's route does not address: the pick is the
/// widget's own and a hub's `tab=` stays the hub's.
class OoSubTabs extends StatefulWidget {
  const OoSubTabs({required this.tabs, super.key});

  final List<OoHubTab> tabs;

  @override
  State<OoSubTabs> createState() => _OoSubTabsState();
}

class _OoSubTabsState extends State<OoSubTabs> {
  String? _selected;

  @override
  Widget build(BuildContext context) => OoHubTabs(
    tabs: widget.tabs,
    selected: _selected,
    onSelect: (tab) => setState(() => _selected = tab),
  );
}
