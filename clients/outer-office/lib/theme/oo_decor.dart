import 'dart:math' as math;

import 'package:material_ui/material_ui.dart';

import 'oo_art.dart';
import 'oo_icon.dart';
import 'oo_theme.dart';

/// A rounded tile holding a duotone icon, like the stat cards of the design reference:
/// `raised` to `surface` with a neutral edge; the icon carries the accent.
class OoTile extends StatelessWidget {
  const OoTile(this.icon, {this.size = 56, this.semanticLabel, super.key});

  final OoIconName icon;

  /// Side in logical pixels; the icon takes 60 % of it.
  final double size;
  final String? semanticLabel;

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    return Container(
      width: size,
      height: size,
      decoration: BoxDecoration(
        borderRadius: BorderRadius.circular(size * 0.26),
        gradient: LinearGradient(
          begin: Alignment.topLeft,
          end: Alignment.bottomRight,
          colors: tokens.gradient(tokens.raised, tokens.surface),
        ),
        border: Border.all(color: tokens.border),
      ),
      alignment: Alignment.center,
      child: OoDuotone(icon, size: size * 0.6, semanticLabel: semanticLabel),
    );
  }
}

/// A status dot in [color]. Always put its meaning in text beside it: colour alone says
/// nothing to some people.
class OoStatusDot extends StatelessWidget {
  const OoStatusDot(this.color, {this.size = 9, super.key});

  final Color color;
  final double size;

  @override
  Widget build(BuildContext context) => Container(
    width: size,
    height: size,
    decoration: BoxDecoration(color: color, shape: BoxShape.circle),
  );
}

/// The Outer Office wordmark: "OO" in Cinzel in the accent gradient and, unless [compact],
/// "OUTER OFFICE" spaced beside it.
class OoWordmark extends StatelessWidget {
  const OoWordmark({this.compact = false, this.size = 30, super.key});

  final bool compact;

  /// The height of "OO", in logical pixels.
  final double size;

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    final mark = ShaderMask(
      blendMode: BlendMode.srcIn,
      shaderCallback: (bounds) => LinearGradient(
        begin: Alignment.topCenter,
        end: Alignment.bottomCenter,
        colors: tokens.accentGradient,
      ).createShader(bounds),
      child: Text(
        'OO',
        style: TextStyle(
          fontFamily: ooDisplayFamily,
          fontWeight: FontWeight.w700,
          fontSize: size,
          height: 1,
          color: tokens.accent,
        ),
      ),
    );
    return Semantics(
      label: 'Outer Office',
      excludeSemantics: true,
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          mark,
          if (!compact) ...[
            SizedBox(width: size * 0.45),
            Text(
              'OUTER OFFICE',
              style: TextStyle(
                fontFamily: ooDisplayFamily,
                fontSize: size * 0.5,
                letterSpacing: size * 0.14,
                color: tokens.text,
              ),
            ),
          ],
        ],
      ),
    );
  }
}

/// A card with a section label ([title], in [ooSectionLabel]), an optional [trailing]
/// widget beside it, and its [child].
class OoPanel extends StatelessWidget {
  const OoPanel({
    required this.title,
    required this.child,
    this.trailing,
    super.key,
  });

  final String title;
  final Widget? trailing;
  final Widget child;

  @override
  Widget build(BuildContext context) => Card(
    child: Padding(
      padding: const EdgeInsets.all(16),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              Expanded(
                child: Semantics(
                  header: true,
                  child: Text(title, style: ooSectionLabel(context)),
                ),
              ),
              ?trailing,
            ],
          ),
          const SizedBox(height: 12),
          child,
        ],
      ),
    ),
  );
}

/// The theme's hero art ([OoTokens.hero]) as the background of [child], decorative only: it
/// fills the top of the page at the art's own shape (a phone gets [minBandHeight]) and fades
/// into the page's colour, so panels float over it and nothing the page holds stretches it.
/// Without art (wallpaper off, high contrast) [child] is shown alone.
///
/// Nothing is plotted on the art: AI6 knows no Station geography.
class OoMapBackground extends StatelessWidget {
  const OoMapBackground({
    required this.child,
    this.minBandHeight = 220,
    super.key,
  });

  final Widget child;

  /// The least height of the art, so a narrow window still shows a map and not a strip.
  final double minBandHeight;

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    final art = tokens.decorated ? tokens.hero : null;
    if (art == null) return child;
    return LayoutBuilder(
      builder: (context, box) {
        final first = art.files.first;
        final band = math.max(
          minBandHeight,
          box.maxWidth * first.height / first.width,
        );
        final physical =
            Size(box.maxWidth, band) * MediaQuery.devicePixelRatioOf(context);
        final file = art.pick(physical);
        Widget image = Image(
          // Decoded at the band, not the file: a wide picture would cost a phone 17 MB.
          image: ResizeImage(
            AssetImage(file.asset),
            width: OoArt.decodeWidth(file, physical),
          ),
          fit: BoxFit.cover,
          width: box.maxWidth,
          height: band,
          excludeFromSemantics: true,
          gaplessPlayback: true,
          // Art that fails to load leaves the plain page; the panels still show.
          errorBuilder: (context, error, stack) => const SizedBox.shrink(),
        );
        if (tokens.heroMatrix case final matrix?) {
          image = ColorFiltered(
            colorFilter: ColorFilter.matrix(matrix),
            child: image,
          );
        }
        return Stack(
          children: [
            Positioned(
              top: 0,
              left: 0,
              right: 0,
              height: band,
              child: ExcludeSemantics(
                child: ShaderMask(
                  blendMode: BlendMode.dstIn,
                  shaderCallback: (rect) => const LinearGradient(
                    begin: Alignment.topCenter,
                    end: Alignment.bottomCenter,
                    colors: [Color(0xFFFFFFFF), Color(0x00FFFFFF)],
                    stops: [0.45, 1],
                  ).createShader(rect),
                  child: image,
                ),
              ),
            ),
            child,
          ],
        );
      },
    );
  }
}
