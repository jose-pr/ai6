import 'package:flutter/foundation.dart'
    show defaultTargetPlatform, TargetPlatform;
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import 'package:xterm2/xterm.dart' show TerminalView;

import '../theme/oo_icon.dart';
import '../theme/oo_tokens.dart';
import 'oo_shell.dart' show OoBreakpoints;

enum OoSearchGroup {
  pages('Pages'),
  settings('Settings'),
  entities('Loaded entities'),
  actions('Actions');

  const OoSearchGroup(this.label);
  final String label;
}

/// A searchable destination or command supplied by the app.
class OoSearchEntry {
  const OoSearchEntry(
    this.group,
    this.icon,
    this.title,
    this.detail,
    this.open, {
    this.keywords = '',
  });

  final OoSearchGroup group;
  final OoIconName icon;
  final String title;
  final String detail;
  final VoidCallback open;
  final String keywords;

  int? match(String query, List<String> words) {
    final label = title.toLowerCase();
    final aliases = keywords.toLowerCase();
    final searchable = '$label ${detail.toLowerCase()} $aliases';
    if (!words.every(searchable.contains)) return null;
    if (label == query || aliases.split(' ').contains(query)) return 0;
    if (label.startsWith(query)) return 1;
    return 2;
  }
}

/// The top bar's search affordance and command palette. The app supplies results
/// and handles their activation.
class OoSearch extends StatefulWidget {
  const OoSearch({
    required this.entries,
    required this.changes,
    required this.limit,
    required this.expanded,
    super.key,
  });

  final Iterable<OoSearchEntry> Function() entries;
  final Listenable changes;
  final int limit;
  final bool expanded;

  static const hint = 'Search pages, settings and loaded items…';
  static const tooltip = 'Open command palette';

  @override
  State<OoSearch> createState() => _OoSearchState();
}

/// Whether [focused] is a terminal or a text input, which keep Ctrl+K for themselves (a shell
/// and an editor both use it to kill a line) and are never taken from by the palette.
bool focusTakesKeys(FocusNode? focused) {
  final context = focused?.context;
  if (context == null) return false;
  return context.widget is EditableText ||
      context.widget is TerminalView ||
      context.findAncestorWidgetOfExactType<EditableText>() != null ||
      context.findAncestorWidgetOfExactType<TerminalView>() != null;
}

class _OoSearchState extends State<OoSearch> {
  final _controller = SearchController();

  @override
  void initState() {
    super.initState();
    HardwareKeyboard.instance.addHandler(_key);
  }

  @override
  void dispose() {
    HardwareKeyboard.instance.removeHandler(_key);
    _controller.dispose();
    super.dispose();
  }

  bool _key(KeyEvent event) {
    if (event is! KeyDownEvent || event.logicalKey != LogicalKeyboardKey.keyK) {
      return false;
    }
    final keyboard = HardwareKeyboard.instance;
    final mac = defaultTargetPlatform == TargetPlatform.macOS;
    if (!(mac ? keyboard.isMetaPressed : keyboard.isControlPressed) ||
        keyboard.isAltPressed ||
        keyboard.isShiftPressed ||
        focusTakesKeys(FocusManager.instance.primaryFocus) ||
        !_controller.isAttached) {
      return false;
    }
    _open();
    return true;
  }

  void _open() {
    if (_controller.isOpen) return;
    _controller.clear();
    _controller.openView();
  }

  bool _actionsOnly(String input) => input.trimLeft().startsWith('>');

  List<OoSearchEntry> _matches(String input) {
    final actions = _actionsOnly(input);
    final text = input.trim().toLowerCase();
    final query = actions ? text.substring(1).trim() : text;
    final words = query.isEmpty
        ? const <String>[]
        : query.split(RegExp(r'\s+'));
    final ranked =
        <(int, int, OoSearchEntry)>[
          for (final (index, entry) in widget.entries().indexed)
            if ((entry.group == OoSearchGroup.actions) == actions &&
                (query.isNotEmpty ||
                    actions ||
                    entry.group == OoSearchGroup.pages))
              if (entry.match(query, words) case final rank?)
                (rank, index, entry),
        ]..sort(
          (a, b) => a.$1 == b.$1 ? a.$2.compareTo(b.$2) : a.$1.compareTo(b.$1),
        );
    return [for (final (_, _, entry) in ranked) entry];
  }

  void _choose(OoSearchEntry entry) {
    _controller.closeView(null);
    entry.open();
  }

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    return SearchAnchor(
      searchController: _controller,
      isFullScreen: MediaQuery.sizeOf(context).width < OoBreakpoints.phone,
      viewHintText: 'Search or type > for actions',
      viewBackgroundColor: tokens.surface,
      dividerColor: tokens.border,
      viewOnSubmitted: (input) {
        if (widget.limit == 0) return;
        if (_matches(input).firstOrNull case final entry?) {
          _choose(entry);
        }
      },
      builder: (context, _) => widget.expanded
          ? Semantics(
              button: true,
              label: 'Search',
              excludeSemantics: true,
              child: Material(
                color: tokens.raised,
                shape: StadiumBorder(side: BorderSide(color: tokens.border)),
                clipBehavior: Clip.antiAlias,
                child: InkWell(
                  onTap: _open,
                  child: SizedBox(
                    height: 44,
                    child: Row(
                      children: [
                        const SizedBox(width: 16),
                        IconTheme.merge(
                          data: IconThemeData(color: tokens.muted, size: 18),
                          child: const OoIcon(OoIconName.search),
                        ),
                        const SizedBox(width: 12),
                        Expanded(
                          child: Text(
                            OoSearch.hint,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: TextStyle(color: tokens.muted, fontSize: 14),
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              ),
            )
          : IconButton(
              tooltip: OoSearch.tooltip,
              onPressed: _open,
              icon: const OoIcon(OoIconName.search),
            ),
      suggestionsBuilder: (_, _) => const [],
      viewBuilder: (_) => ListenableBuilder(
        listenable: Listenable.merge([_controller, widget.changes]),
        builder: (context, _) => _results(context),
      ),
    );
  }

  Widget _results(BuildContext context) {
    final tokens = OoTokens.of(context);
    final actions = _actionsOnly(_controller.text);
    final matches = _matches(_controller.text);
    final limit = widget.limit;
    final groups = <OoSearchGroup, List<OoSearchEntry>>{};
    for (final entry in matches.take(limit)) {
      (groups[entry.group] ??= []).add(entry);
    }
    final message = switch ((actions, groups.isEmpty, matches.length > limit)) {
      (true, true, _) => 'No matching actions',
      (false, true, _) => 'No matches in the loaded board',
      (true, false, true) => 'First $limit of ${matches.length} actions',
      (false, false, true) =>
        'First $limit of ${matches.length} results in the loaded board',
      (false, false, false) => 'Results in the loaded board',
      _ => null,
    };
    return ListView(
      key: ValueKey(_controller.text),
      children: [
        if (message != null)
          ListTile(
            dense: true,
            title: Text(message, style: TextStyle(color: tokens.muted)),
          ),
        for (final MapEntry(key: group, value: entries) in groups.entries) ...[
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 12, 16, 4),
            child: Semantics(
              header: true,
              child: Text(
                group.label,
                style: Theme.of(context).textTheme.labelLarge,
              ),
            ),
          ),
          for (final entry in entries)
            ListTile(
              leading: IconTheme.merge(
                data: IconThemeData(color: tokens.accent, size: 20),
                child: OoIcon(entry.icon),
              ),
              title: Text(
                entry.title,
                maxLines: 2,
                overflow: TextOverflow.ellipsis,
              ),
              subtitle: entry.detail.isEmpty
                  ? null
                  : Text(
                      entry.detail,
                      maxLines: 2,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(color: tokens.muted),
                    ),
              onTap: () => _choose(entry),
            ),
        ],
      ],
    );
  }
}
