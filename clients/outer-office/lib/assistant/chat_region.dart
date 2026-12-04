import 'dart:async';

import 'package:flutter/gestures.dart' show DragStartBehavior;
import 'package:flutter/semantics.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../charges/attach_view.dart';
import '../routes/oo_route.dart';
import '../shell/oo_shell.dart';
import '../theme/oo_icon.dart';
import '../theme/oo_theme.dart';
import 'assistant_controller.dart';
import 'assistant_panel.dart';
import 'chat_layout.dart';
import 'chat_scope.dart';
import 'chat_talk.dart';
import 'chat_parts.dart' show ChatAvatar;
import 'entry_kind.dart' show holdsMarks;
import 'navigation_card.dart';

/// How long [chat] takes to move, unless the platform asks for no animations.
Duration chatTransition(BuildContext context, MoneypennyChat chat) =>
    MediaQuery.disableAnimationsOf(context)
    ? Duration.zero
    : Duration(milliseconds: chat.settings.transitionMs);

/// Moneypenny's chat around the app shell [child]: her keyboard shortcuts, the full-screen
/// chat of narrow windows, her own window, and the layout [personId] chose last time.
///
/// Without a [chat] (the preview, or before sign-in) it is only [child].
class ChatShell extends StatefulWidget {
  const ChatShell({
    required this.chat,
    required this.child,
    this.personId,
    this.route,
    this.operations = const [],
    this.onLink,
    this.onMemory,
    this.onOwnAgent,
    super.key,
  });

  final MoneypennyChat? chat;
  final Widget child;
  final String? personId;

  /// The route of the app page the person is on, sent with each message to her.
  final OoRoute? route;

  /// The Operations the person may pick as the chat's scope.
  final List<String> operations;

  /// Opens an app page one of her views, links or navigation cards points to.
  final void Function(String link)? onLink;

  /// Opens her memory of the person above the given context.
  final void Function(BuildContext context)? onMemory;

  /// Opens the Your agents page for the given context.
  final void Function(BuildContext context)? onOwnAgent;

  @override
  State<ChatShell> createState() => _ChatShellState();
}

class _ChatShellState extends State<ChatShell> {
  ModalRoute<Object?>? _route;
  StreamSubscription<AssistantEntry>? _arrivals;

  @override
  void initState() {
    super.initState();
    widget.chat?.addListener(_changed);
    HardwareKeyboard.instance.addHandler(_key);
    _hand(widget.chat);
    _listen(widget.chat);
  }

  void _listen(MoneypennyChat? chat) {
    unawaited(_arrivals?.cancel());
    _arrivals = chat?.controller.arrivals.listen(_arrived);
  }

  /// Opens a page she offers at once when the person chose that and nothing (a dialog, a
  /// sheet) covers the page. Otherwise the card waits for Open: always when the conversation
  /// holds marks (she read what an exposed Run wrote), whatever the person chose.
  void _arrived(AssistantEntry entry) {
    final chat = widget.chat;
    if (entry.role != 'navigation' ||
        chat == null ||
        !mounted ||
        !chat.followAtOnce ||
        holdsMarks(entry.data) ||
        !(_route?.isCurrent ?? true)) {
      return;
    }
    final OoRoute route;
    try {
      route = navigationRoute(entry.data);
    } on FormatException {
      return;
    }
    widget.onLink?.call(route.toUri());
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _route = ModalRoute.of(context);
  }

  @override
  void didUpdateWidget(ChatShell old) {
    super.didUpdateWidget(old);
    if (old.chat != widget.chat) {
      old.chat?.removeListener(_changed);
      widget.chat?.addListener(_changed);
      _listen(widget.chat);
    }
    _hand(widget.chat);
  }

  @override
  void dispose() {
    unawaited(_arrivals?.cancel());
    HardwareKeyboard.instance.removeHandler(_key);
    widget.chat?.removeListener(_changed);
    super.dispose();
  }

  /// Gives [chat] this page's context and callbacks, and restores the person's layout.
  void _hand(MoneypennyChat? chat) {
    if (chat == null) return;
    chat
      ..onLink = widget.onLink
      ..onMemory = widget.onMemory
      ..onOwnAgent = widget.onOwnAgent
      ..operations = widget.operations;
    final route = widget.route;
    final person = widget.personId;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || widget.chat != chat) return;
      if (chat.route.value != route) chat.route.value = route;
      if (person != null && chat.person != person) {
        final narrow = MediaQuery.sizeOf(context).width < OoBreakpoints.compact;
        chat.restore(person, narrow: narrow);
      }
    });
  }

  void _changed() {
    if (!mounted) return;
    setState(() {});
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) widget.chat?.syncWindow(context);
    });
  }

  bool _key(KeyEvent event) {
    final chat = widget.chat;
    // Something covers the page (a dialog, the Memory page): its keys are its own.
    if (chat == null || !mounted || !(_route?.isCurrent ?? true)) return false;
    return chat.handleKey(event, width: MediaQuery.sizeOf(context).width);
  }

  @override
  Widget build(BuildContext context) {
    final chat = widget.chat;
    if (chat == null) return widget.child;
    final full =
        chatPlacement(chat.layout, MediaQuery.sizeOf(context).width) ==
        ChatPlacement.fullScreen;
    return Stack(
      fit: StackFit.expand,
      children: [
        // One view at a time; the page stays mounted underneath.
        Offstage(
          key: const ValueKey('app-page'),
          offstage: full,
          child: TickerMode(enabled: !full, child: widget.child),
        ),
        if (full)
          _Entrance(
            chat: chat,
            key: const ValueKey('chat-full'),
            from: const Offset(0, 0.03),
            child: Material(
              color: OoTokens.of(context).bg,
              child: SafeArea(
                child: ChatPanel(
                  chat: chat,
                  placement: ChatPlacement.fullScreen,
                ),
              ),
            ),
          ),
      ],
    );
  }
}

/// The page [child] in the shell's centre, with Moneypenny's chat beside it (resizable),
/// over it (a modal sheet), in its place (expanded, the page kept offstage so its scroll
/// and filters survive), or a note that she is in her own window.
class ChatRegion extends StatelessWidget {
  const ChatRegion({
    required this.chat,
    required this.pageLabel,
    required this.child,
    super.key,
  });

  final MoneypennyChat? chat;

  /// The current page's name, for "Back to …" when expanded.
  final String pageLabel;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final chat = this.chat;
    if (chat == null) return child;
    return ListenableBuilder(
      listenable: chat,
      builder: (context, _) {
        final placement = chatPlacement(
          chat.layout,
          MediaQuery.sizeOf(context).width,
        );
        return LayoutBuilder(
          builder: (context, constraints) {
            final settings = chat.settings;
            final widest = settings.clamp(
              constraints.maxWidth - settings.minPageWidth,
            );
            final width = chat.width.clamp(settings.minWidth, widest);
            final side = placement == ChatPlacement.side;
            final centre = placement == ChatPlacement.centre;
            return Stack(
              children: [
                Positioned.fill(
                  key: const ValueKey('app-page'),
                  right: side ? width + _ResizeHandle.width : 0,
                  child: Offstage(
                    offstage: centre,
                    child: TickerMode(enabled: !centre, child: child),
                  ),
                ),
                if (side)
                  Positioned(
                    key: const ValueKey('chat-side'),
                    top: 0,
                    bottom: 0,
                    right: 0,
                    width: width + _ResizeHandle.width,
                    child: _Entrance(
                      chat: chat,
                      from: const Offset(0.08, 0),
                      child: Row(
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        children: [
                          _ResizeHandle(chat: chat, widest: widest),
                          Expanded(
                            child: Material(
                              color: OoTokens.of(context).surface,
                              child: ChatPanel(
                                chat: chat,
                                placement: placement,
                              ),
                            ),
                          ),
                        ],
                      ),
                    ),
                  ),
                if (placement == ChatPlacement.sheet) ...[
                  Positioned.fill(
                    key: const ValueKey('chat-barrier'),
                    child: ModalBarrier(
                      color: Colors.black54,
                      dismissible: true,
                      onDismiss: chat.collapse,
                      semanticsLabel: 'Close Moneypenny',
                    ),
                  ),
                  Positioned(
                    key: const ValueKey('chat-sheet'),
                    top: 0,
                    bottom: 0,
                    right: 0,
                    width: width.clamp(0, constraints.maxWidth),
                    child: BlockSemantics(
                      child: _Entrance(
                        chat: chat,
                        from: const Offset(1, 0),
                        child: Material(
                          elevation: 8,
                          color: OoTokens.of(context).surface,
                          child: ChatPanel(chat: chat, placement: placement),
                        ),
                      ),
                    ),
                  ),
                ],
                if (centre)
                  Positioned.fill(
                    key: const ValueKey('chat-centre'),
                    child: _Entrance(
                      chat: chat,
                      from: const Offset(0, 0.02),
                      child: Material(
                        color: OoTokens.of(context).bg,
                        child: ChatPanel(
                          chat: chat,
                          placement: placement,
                          pageLabel: pageLabel,
                        ),
                      ),
                    ),
                  ),
                if (placement == ChatPlacement.away)
                  Positioned(
                    key: const ValueKey('chat-away'),
                    right: 16,
                    bottom: 16,
                    child: _AwayNote(chat: chat),
                  ),
              ],
            );
          },
        );
      },
    );
  }
}

/// The one mounted chat: the conversation, its header buttons for [placement], and the
/// "Moneypenny" landmark around it. [inWindow] is her own window.
class ChatPanel extends StatelessWidget {
  const ChatPanel({
    required this.chat,
    required this.placement,
    this.pageLabel,
    this.inWindow = false,
    this.onBringBack,
    this.onHide,
    super.key,
  });

  final MoneypennyChat chat;
  final ChatPlacement placement;

  /// The page "Back to …" returns to, where [placement] is centre.
  final String? pageLabel;
  final bool inWindow;

  /// What Bring back and Hide do in a window that is a second copy of the app (the browser's
  /// pop-out); by default they act on [chat].
  final VoidCallback? onBringBack;
  final VoidCallback? onHide;

  @override
  Widget build(BuildContext context) {
    final panel = Semantics(
      container: true,
      explicitChildNodes: true,
      role: SemanticsRole.complementary,
      label: 'Moneypenny',
      child: Focus(
        focusNode: chat.region,
        child: ListenableBuilder(
          listenable: Listenable.merge([chat.route, chat]),
          builder: (context, _) => AssistantPanel(
            // Keeps the scroll and the panel's state as it moves around the page. The
            // full-screen chat mounts its own: moving a keyed subtree out of it into the
            // page's just-onstage region fails Flutter's semantics geometry assertion.
            key: inWindow || placement == ChatPlacement.fullScreen
                ? null
                : chat.panelKey,
            controller: chat.controller,
            route: chat.scope,
            scopeBar: ChatScopeBar(
              scope: chat.scope,
              offered: chat.offeredScope,
              operations: chat.operations,
              following: chat.scopeMode == ChatScopeMode.followPage,
              onPick: chat.pinScope,
              onClear: chat.clearScope,
              onFollow: chat.followPage,
            ),
            onOpen: (link) => chat.onLink?.call(link),
            onMemory: chat.onMemory == null
                ? null
                : () => chat.onMemory?.call(context),
            onOwnAgent: chat.onOwnAgent == null
                ? null
                : () => chat.onOwnAgent?.call(context),
            proposalWait: chat.proposalWait,
            pageActions: chat.pageActions,
            missions: chat.missions,
            transcripts: chat.transcripts,
            imageInput: chat.imageInput,
            imageLoader: chat.imageLoader,
            commands: chat.commands,
            onCommandMenu: (open) => chat.commandMenuOpen = open,
            followAtOnce: chat.followAtOnce,
            onFollowAtOnce: chat.setFollowAtOnce,
            onClose: placement == ChatPlacement.fullScreen
                ? chat.collapse
                : null,
            closeTooltip: withShortcut('Close Moneypenny', ChatShortcut.toggle),
            actions: _actions(),
            message: chat.message,
            composerFocus: chat.composer,
            label: chat.label,
            textWidth: placement == ChatPlacement.centre
                ? chat.settings.textWidth
                : null,
            talkPicker: chat.talk == null
                ? null
                : TalkingToPicker(
                    source: chat.talk!,
                    talking: chat.talking,
                    onPick: chat.talkTo,
                  ),
            ownAgents: chat.ownAgents,
            attached: _attached(),
            talkingTo: switch (chat.talking) {
              final run? when chat.talk?.token != null => (
                title: run.label,
                avatar: ChatAvatar(label: run.agent ?? 'Agent', size: 40),
              ),
              _ => null,
            },
          ),
        ),
      ),
    );
    final body = switch (placement) {
      ChatPlacement.centre => Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 12, 16, 0),
            child: ActionChip(
              avatar: const Icon(Icons.arrow_back, size: 18),
              label: Text('Back to ${pageLabel ?? 'the page'}'),
              tooltip: withShortcut('Back to the side', ChatShortcut.expand),
              onPressed: chat.dock,
            ),
          ),
          Expanded(child: panel),
        ],
      ),
      _ => panel,
    };
    final noticed = ListenableBuilder(
      listenable: chat,
      builder: (context, _) => chat.windowNotice == null
          ? body
          : Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                _WindowNotice(chat: chat),
                Expanded(child: body),
              ],
            ),
    );
    return _FocusWhenConnected(
      chat: chat,
      child: placement.modal ? FocusScope(child: noticed) : noticed,
    );
  }

  /// The Run's view while the chat talks to one, else null.
  Widget? _attached() {
    final run = chat.talking;
    final source = chat.talk;
    final token = source?.token;
    if (run == null || source == null || token == null) return null;
    return AttachView(
      // Another Run attaches afresh.
      key: ValueKey(run.id),
      token: token,
      target: run.target,
      connect: source.connect,
      canInterrupt: run.canInterrupt,
      agent: run.agent,
      me: source.me,
      textWidth: placement == ChatPlacement.centre
          ? chat.settings.textWidth
          : null,
    );
  }

  List<Widget> _actions() {
    IconButton button(String tooltip, IconData icon, VoidCallback onPressed) =>
        IconButton(
          tooltip: tooltip,
          visualDensity: VisualDensity.compact,
          onPressed: onPressed,
          icon: Icon(icon),
        );
    return [
      if (inWindow)
        button(
          withShortcut('Bring back', ChatShortcut.popOut),
          Icons.input,
          onBringBack ?? chat.togglePopOut,
        )
      else ...[
        if (placement == ChatPlacement.centre)
          button(
            withShortcut('Back to the side', ChatShortcut.expand),
            Icons.close_fullscreen,
            chat.toggleExpanded,
          )
        else if (placement != ChatPlacement.fullScreen)
          button(
            withShortcut('Expand', ChatShortcut.expand),
            Icons.open_in_full,
            chat.toggleExpanded,
          ),
        if (chat.canPopOut)
          button(
            withShortcut('Pop out', ChatShortcut.popOut),
            Icons.open_in_new,
            chat.togglePopOut,
          ),
      ],
      if (placement != ChatPlacement.fullScreen)
        button(
          withShortcut('Hide Moneypenny', ChatShortcut.toggle),
          Icons.close,
          onHide ?? chat.collapse,
        ),
    ];
  }
}

/// Says why her window did not open, on the warning note the rest of the app uses.
class _WindowNotice extends StatelessWidget {
  const _WindowNotice({required this.chat});

  final MoneypennyChat chat;

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    return Semantics(
      liveRegion: true,
      child: Material(
        color: Color.alphaBlend(
          tokens.warning.withValues(alpha: 0.14),
          tokens.raised,
        ),
        child: Padding(
          padding: const EdgeInsets.fromLTRB(16, 4, 4, 4),
          child: Row(
            children: [
              Icon(Icons.warning_amber, color: tokens.warning, size: 20),
              const SizedBox(width: 8),
              Expanded(
                child: Text(
                  chat.windowNotice ?? '',
                  style: TextStyle(color: tokens.text),
                ),
              ),
              IconButton(
                tooltip: 'Dismiss',
                onPressed: chat.dismissWindowNotice,
                icon: const Icon(Icons.close),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

/// Focuses the composer once the conversation connects, when a shortcut or button asked
/// for it before then (the composer is disabled until it connects).
class _FocusWhenConnected extends StatefulWidget {
  const _FocusWhenConnected({required this.chat, required this.child});

  final MoneypennyChat chat;
  final Widget child;

  @override
  State<_FocusWhenConnected> createState() => _FocusWhenConnectedState();
}

class _FocusWhenConnectedState extends State<_FocusWhenConnected> {
  @override
  void initState() {
    super.initState();
    widget.chat.controller.addListener(_connected);
  }

  @override
  void didUpdateWidget(_FocusWhenConnected old) {
    super.didUpdateWidget(old);
    if (old.chat != widget.chat) {
      old.chat.controller.removeListener(_connected);
      widget.chat.controller.addListener(_connected);
    }
  }

  @override
  void dispose() {
    widget.chat.controller.removeListener(_connected);
    super.dispose();
  }

  void _connected() {
    if (!widget.chat.controller.connected) return;
    WidgetsBinding.instance.addPostFrameCallback(
      (_) => mounted ? widget.chat.takePendingFocus() : null,
    );
  }

  @override
  Widget build(BuildContext context) => widget.child;
}

/// Where she is in her own window: says so, with Bring back.
class _AwayNote extends StatelessWidget {
  const _AwayNote({required this.chat});

  final MoneypennyChat chat;

  @override
  Widget build(BuildContext context) => Semantics(
    container: true,
    role: SemanticsRole.complementary,
    label: 'Moneypenny',
    child: Card(
      child: Padding(
        padding: const EdgeInsets.fromLTRB(16, 10, 8, 10),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          spacing: 12,
          children: [
            const ExcludeSemantics(child: MoneypennyAvatar()),
            const Text('Moneypenny is in her own window'),
            TextButton(
              onPressed: chat.togglePopOut,
              child: Tooltip(
                message: withShortcut('Bring back', ChatShortcut.popOut),
                child: const Text('Bring back'),
              ),
            ),
          ],
        ),
      ),
    ),
  );
}

/// The handle between the page and the docked chat: dragged, or moved with the arrow keys
/// [ChatSettings.widthStep] at a time, it sets the chat's width up to [widest].
class _ResizeHandle extends StatefulWidget {
  const _ResizeHandle({required this.chat, required this.widest});

  /// Its own width, in logical pixels.
  static const double width = 8;

  final MoneypennyChat chat;
  final double widest;

  @override
  State<_ResizeHandle> createState() => _ResizeHandleState();
}

class _ResizeHandleState extends State<_ResizeHandle> {
  bool _hovered = false;
  bool _focused = false;

  double get _width =>
      widget.chat.width.clamp(widget.chat.settings.minWidth, widget.widest);

  void _resize(double width, {bool save = true}) => widget.chat.resize(
    width.clamp(widget.chat.settings.minWidth, widget.widest),
    save: save,
  );

  KeyEventResult _key(FocusNode _, KeyEvent event) {
    if (event is! KeyDownEvent && event is! KeyRepeatEvent) {
      return KeyEventResult.ignored;
    }
    // The chat is on the right: the handle moving left widens it.
    if (event.logicalKey == LogicalKeyboardKey.arrowLeft) {
      _resize(_width + widget.chat.settings.widthStep);
    } else if (event.logicalKey == LogicalKeyboardKey.arrowRight) {
      _resize(_width - widget.chat.settings.widthStep);
    } else {
      return KeyEventResult.ignored;
    }
    return KeyEventResult.handled;
  }

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    final active = _hovered || _focused;
    final width = _width.round();
    return Semantics(
      slider: true,
      label: 'Moneypenny width',
      value: '$width pixels',
      increasedValue:
          '${(_width + widget.chat.settings.widthStep).clamp(widget.chat.settings.minWidth, widget.widest).round()} pixels',
      decreasedValue:
          '${(_width - widget.chat.settings.widthStep).clamp(widget.chat.settings.minWidth, widget.widest).round()} pixels',
      onIncrease: () => _resize(_width + widget.chat.settings.widthStep),
      onDecrease: () => _resize(_width - widget.chat.settings.widthStep),
      child: Focus(
        onKeyEvent: _key,
        onFocusChange: (focused) => setState(() => _focused = focused),
        child: MouseRegion(
          cursor: SystemMouseCursors.resizeColumn,
          onEnter: (_) => setState(() => _hovered = true),
          onExit: (_) => setState(() => _hovered = false),
          child: GestureDetector(
            behavior: HitTestBehavior.opaque,
            // The window's text selection competes for the drag; from the touch-down point
            // the edge still follows the pointer the whole way.
            dragStartBehavior: DragStartBehavior.down,
            onHorizontalDragUpdate: (details) =>
                _resize(_width - details.delta.dx, save: false),
            onHorizontalDragEnd: (_) => _resize(_width),
            child: SizedBox(
              width: _ResizeHandle.width,
              child: Center(
                child: AnimatedContainer(
                  duration: chatTransition(context, widget.chat),
                  width: active ? 3 : 1,
                  color: _focused ? tokens.accent : tokens.border,
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// Slides and fades [child] in from [from] (a fraction of its size) when it appears.
class _Entrance extends StatelessWidget {
  const _Entrance({
    required this.chat,
    required this.from,
    required this.child,
    super.key,
  });

  final MoneypennyChat chat;
  final Offset from;
  final Widget child;

  @override
  Widget build(BuildContext context) => TweenAnimationBuilder<double>(
    tween: Tween(begin: 0, end: 1),
    duration: chatTransition(context, chat),
    curve: Curves.easeOutCubic,
    child: child,
    builder: (context, t, child) => FractionalTranslation(
      translation: from * (1 - t),
      child: Opacity(opacity: t, child: child),
    ),
  );
}

/// The top bar's Moneypenny button: opens the chat where it was last open, shows her own
/// window, or hides the chat; a dot says she answered or proposed something while hidden.
class MoneypennyButton extends StatelessWidget {
  const MoneypennyButton({required this.chat, super.key});

  final MoneypennyChat chat;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: chat,
    builder: (context, _) {
      final (String tooltip, VoidCallback onPressed) = switch (chat.layout) {
        ChatLayout.collapsed => ('Ask Moneypenny', chat.open),
        ChatLayout.popped => ('Go to Moneypenny\'s window', chat.focusComposer),
        _ => ('Hide Moneypenny', chat.collapse),
      };
      return Semantics(
        value: chat.unseen ? 'She has something new' : null,
        child: IconButton(
          tooltip: withShortcut(tooltip, ChatShortcut.toggle),
          isSelected: chat.layout != ChatLayout.collapsed,
          onPressed: onPressed,
          icon: Badge(
            isLabelVisible: chat.unseen,
            smallSize: 9,
            child: const OoIcon(OoIconName.moneypenny),
          ),
        ),
      );
    },
  );
}
