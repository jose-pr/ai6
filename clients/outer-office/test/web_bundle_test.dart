import 'dart:io';

import 'package:flutter_test/flutter_test.dart';

/// The hrefs and srcs of [html], in document order.
List<RegExpMatch> references(String html) =>
    RegExp(r'''\b(?:href|src)\s*=\s*["']([^"']*)["']''')
        .allMatches(html)
        .toList();

void main() {
  test('index.html takes its base from where the page is served', () {
    final html = File('web/index.html').readAsStringSync();
    expect(html, isNot(contains('FLUTTER_BASE_HREF')));
    expect(html, isNot(contains('<base')));
    // The base script is the first reference, so every later one resolves against it.
    expect(references(html).first.group(1), 'oo_base.js');
    final script = File('web/oo_base.js').readAsStringSync();
    expect(script, contains('location.pathname'));
    expect(script, contains('<base href='));
    expect(script, isNot(contains('FLUTTER_BASE_HREF')));
  });

  test('the base script does not need a script-src of unsafe-inline', () {
    final html = File('web/index.html').readAsStringSync();
    expect(
      RegExp(r'<script(?![^>]*\bsrc=)[^>]*>').hasMatch(html),
      isFalse,
      reason: 'no inline script: the documented CSP is script-src \'self\'',
    );
  });
}
