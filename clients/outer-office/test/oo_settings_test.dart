import 'dart:async';
import 'dart:convert';

// Intake forms use Flutter's TextField.
// ignore: deprecated_member_use
import 'package:flutter/material.dart' as flutter show TextField;
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:material_ui/material_ui.dart';
import 'package:outer_office/access/operator_preferences.dart';
import 'package:outer_office/forms/form_host.dart';
import 'package:outer_office/main.dart';
import 'package:outer_office/routes/oo_route.dart';
import 'package:outer_office/settings/config_format.dart';
import 'package:outer_office/settings/oo_config.dart';
import 'package:outer_office/settings/oo_schema.dart';
import 'package:outer_office/settings/oo_settings_section.dart';
import 'package:outer_office/theme/oo_art.dart';
import 'package:outer_office/theme/oo_tokens.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// How the app holds each `[oo.table] key`, read back from a file with nothing in it.
Map<String, Object?> _held(OoConfig config) {
  final chat = config.chat;
  final limits = config.limits;
  final refresh = limits.refresh;
  final controls = limits.controls;
  final pages = limits.pages;
  final terminal = limits.terminal;
  final inputs = limits.inputs;
  return {
    'appearance.theme': config.theme,
    'chat.min_width': chat.minWidth,
    'chat.max_width': chat.maxWidth,
    'chat.width': chat.width,
    'chat.width_step': chat.widthStep,
    'chat.min_page_width': chat.minPageWidth,
    'chat.text_width': chat.textWidth,
    'chat.window_width': chat.windowWidth,
    'chat.window_height': chat.windowHeight,
    'chat.transition_ms': chat.transitionMs,
    'chat.connect_timeout': chat.connectTimeout,
    'chat.retry_delay': chat.retryDelay,
    'chat.retry_max_delay': chat.retryMaxDelay,
    'routes.text_bytes': config.routeLimits.textBytes,
    'art.max_width': config.art.maxWidth,
    'refresh.runs': refresh.runs,
    'refresh.overview': refresh.overview,
    'refresh.timeline': refresh.timeline,
    'refresh.pools': refresh.pools,
    'refresh.slow': refresh.slow,
    'refresh.profile': refresh.profile,
    'refresh.hidden': refresh.hidden,
    'refresh.silent_intervals': refresh.silentIntervals,
    'refresh.renew_before': refresh.renewBefore,
    'refresh.renew_retry': refresh.renewRetry,
    'controls.wait': controls.wait,
    'controls.poll': controls.poll,
    'controls.confirming': controls.confirming,
    'pages.timeline': pages.timeline,
    'pages.audit': pages.audit,
    'pages.summary': pages.summary,
    'pages.search': pages.search,
    'terminal.scrollback_lines': terminal.scrollbackLines,
    'terminal.connect_timeout': terminal.connectTimeout,
    'terminal.retry_delay': terminal.retryDelay,
    'terminal.retry_max_delay': terminal.retryMaxDelay,
    'limits.mission_title_chars': inputs.missionTitleChars,
    'limits.mission_prompt_chars': inputs.missionPromptChars,
    'limits.reason_chars': inputs.reasonChars,
    'agents.origins': limits.agents.origins,
    'agents.unverified': limits.agents.unverified,
    'agents.ai6ctl_from_path': limits.agents.ai6ctlFromPath,
  };
}

/// A schema's default as the app holds it.
Object? _asHeld(String table, String key) {
  final field = OoSchema.field(table, key);
  final declared = field['default'];
  if (field['format'] == 'seconds') {
    return Duration(
      microseconds: ((declared as num) * Duration.microsecondsPerSecond)
          .round(),
    );
  }
  return declared;
}

void main() {
  test('every default the app holds is the one its schema states', () {
    final held = _held(OoConfig.parse(''));
    final declared = <String>{
      for (final table in OoSchema.tables)
        // The web page's bootstrap reads [oo.assets], before the app runs.
        if (table != 'assets')
          for (final key in OoSchema.keysOf(table)) '$table.$key',
    };
    expect(held.keys.toSet(), declared);
    for (final path in declared) {
      final [table, key] = path.split('.');
      expect(held[path], _asHeld(table, key), reason: path);
    }
    // The const constructors read the same constants.
    expect(_held(OoConfig.none), held);
    expect(const ChatSettings().width, held['chat.width']);
    expect(const OoRouteLimits().textBytes, held['routes.text_bytes']);
    expect(const OoArtLimits().maxWidth, held['art.max_width']);
    expect(const RefreshSettings().renewRetry, held['refresh.renew_retry']);
    expect(
      const TerminalSettings().scrollbackLines,
      held['terminal.scrollback_lines'],
    );
  });

  test('the themes the schema offers are the ones there are', () {
    final offered = OoSchema.field('appearance', 'theme')['examples'] as List;
    expect(offered.toSet(), {
      ...OoThemeId.values.map((one) => one.id),
      'system',
    });
  });

  group('a value is held to its schema, by name and never quoted', () {
    const planted = 'p1anted-secret';
    for (final (toml, name) in [
      ('[oo.chat]\nwidth = "$planted"\n', 'oo.chat.width'),
      ('[oo.chat]\nwidth = 0\n', 'oo.chat.width'),
      ('[oo.chat]\ntransition_ms = 1.5\n', 'oo.chat.transition_ms'),
      ('[oo.refresh]\nruns = -1\n', 'oo.refresh.runs'),
      ('[oo.refresh]\nrenew_retry = 0\n', 'oo.refresh.renew_retry'),
      ('[oo.refresh]\nsilent_intervals = 0\n', 'oo.refresh.silent_intervals'),
      ('[oo.controls]\npoll = 0\n', 'oo.controls.poll'),
      ('[oo.pages]\naudit = 0\n', 'oo.pages.audit'),
      ('[oo.limits]\nreason_chars = -1\n', 'oo.limits.reason_chars'),
      ('[oo.routes]\ntext_bytes = 0\n', 'oo.routes.text_bytes'),
      ('[oo.art]\nmax_width = 0\n', 'oo.art.max_width'),
      ('[oo.appearance]\ntheme = 7\n', 'oo.appearance.theme'),
      ('[oo.chat]\n$planted = 1\n', 'unknown key'),
      ('[oo.$planted]\nx = 1\n', 'unknown table'),
    ]) {
      test(name, () {
        expect(
          () => OoConfig.parse(toml),
          throwsA(
            isA<FormatException>().having(
              (error) => error.message,
              'message',
              name.startsWith('unknown')
                  ? contains(name)
                  : allOf(contains(name), isNot(contains(planted))),
            ),
          ),
        );
      });
    }
    test('what the schema allows reads, 0 where 0 means something', () {
      final read = OoConfig.parse(
        '[oo.refresh]\nruns = 0\n[oo.limits]\nreason_chars = 0\n'
        '[oo.controls]\nwait = 0\n[oo.chat]\ntransition_ms = 0\n',
      );
      expect(read.limits.refresh.runs, isNull);
      expect(read.limits.inputs.reasonChars, 0);
      expect(read.limits.controls.wait, Duration.zero);
      expect(read.chat.transitionMs, 0);
    });
  });

  group('writing [oo] back', () {
    const others =
        '[provider]\npassword = { file = "pass" } # keep me\n'
        '[unex]\nurl = "https://ai6.example"\n';
    final oo = {
      'chat': {'width': 500.0},
      'pages': {'audit': 40},
    };

    test('TOML keeps every other section and its comments', () {
      final written = withOoSettings(
        '$others[oo.chat]\nmax_width = 800 # gone with the table\n[station]\nid = "a"\n',
        oo,
        path: 'ai6.cfg',
      );
      expect(written, contains('# keep me'));
      expect(written, contains('[station]\nid = "a"'));
      expect(written, isNot(contains('max_width')));
      final read = OoConfig.parse(written, path: 'ai6.cfg');
      expect(read.chat.width, 500);
      expect(read.limits.pages.audit, 40);
      expect(read.unexUrl.toString(), 'https://ai6.example');
    });

    test('JSON and YAML say the same, and nothing left removes the table', () {
      for (final (text, path) in [
        (
          '{"unex": {"url": "https://a.example"}, "oo": {"pages": {"audit": 7}}}',
          'a.json',
        ),
        (
          '# keep me\nunex:\n  url: https://a.example\noo:\n  pages:\n    audit: 7\n',
          'a.yaml',
        ),
      ]) {
        final written = withOoSettings(text, oo, path: path);
        expect(readConfig(written, path: path)['oo'], oo, reason: path);
        final emptied = withOoSettings(text, const {}, path: path);
        expect(readConfig(emptied, path: path).containsKey('oo'), isFalse);
        expect(
          OoConfig.parse(emptied, path: path).unexUrl.toString(),
          'https://a.example',
        );
      }
      expect(
        withOoSettings(others, const {}, path: 'ai6.cfg'),
        contains('# keep me'),
      );
    });

    test('only what differs from its default is kept', () {
      expect(
        OoSchema.withoutDefaults({
          'chat': {
            'width': OoSchema.defaultOf('chat', 'width'),
            'text_width': 800.0,
          },
          'pages': {'audit': OoSchema.defaultOf('pages', 'audit')},
          'nothing': {'at': 1},
        }),
        {
          'chat': {'text_width': 800.0},
        },
      );
    });
  });

  group('the settings form', () {
    Future<void> show(WidgetTester tester, Widget section) async {
      tester.view.physicalSize = const Size(800, 1600);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      await tester.pumpWidget(
        MaterialApp(
          localizationsDelegates: const [flutterMaterialLocalizations],
          home: Scaffold(
            body: Padding(
              padding: const EdgeInsets.all(8),
              child: SingleChildScrollView(child: section),
            ),
          ),
        ),
      );
      await tester.tap(find.text('Outer Office settings'));
      await tester.pumpAndSettle();
    }

    test('fits its schema, judged by guatiao_intake, for every table', () {
      final model = ooFormModel(schema: OoSchema.schema, form: OoSchema.form);
      addTearDown(model.close);
      expect(model.schema.member('chat')?.title, "Moneypenny's chat");
      final fields = {for (final group in model.layout('')) ...group.fields};
      expect(fields, containsAll(OoSchema.tables));
    });

    testWidgets('shows what the file says, and saves a change to it', (
      tester,
    ) async {
      var file =
          '[unex]\nurl = "https://ai6.example"\n[oo.pages]\naudit = 40\n';
      await show(
        tester,
        OoSettingsSection(
          read: () => file,
          write: (text) async => file = text,
          path: 'ai6.cfg',
        ),
      );
      expect(find.text('How much a page asks for'), findsWidgets);
      await tester.ensureVisible(find.text('Save settings'));
      await tester.tap(find.text('Save settings'));
      await tester.pumpAndSettle();
      expect(find.textContaining('Saved.'), findsOneWidget);
      expect(file, contains('url = "https://ai6.example"'));
      final read = OoConfig.parse(file, path: 'ai6.cfg');
      expect(read.limits.pages.audit, 40);
      expect(read.limits.pages.search, const PageSettings().search);
    });

    testWidgets('changes nothing where the file is the deployment\'s', (
      tester,
    ) async {
      await show(
        tester,
        OoSettingsSection(read: () => '[oo.pages]\naudit = 40\n'),
      );
      expect(find.textContaining("this deployment's"), findsOneWidget);
      expect(find.text('Save settings'), findsNothing);
    });

    testWidgets(
      'web settings save, reload and stay with the signed-in person',
      (tester) async {
        var signedIn = 'alice';
        final records = <String, Object?>{};
        var refuseWrite = false;
        SharedPreferences.setMockInitialValues({});
        final appearance = AppearancePreferences.browser();
        final deployment = OoConfig.parse('''
[oo.appearance]
theme = "dusk"
[oo.chat]
width = 430
[oo.pages]
audit = 40
[oo.routes]
text_bytes = 512
[oo.art]
max_width = 400
[oo.refresh]
runs = 0
[oo.assets]
cdn = "fonts"
''');
        final client = MockClient((request) async {
          final token = request.headers['authorization'];
          switch (request.url.path) {
            case '/v1/auth/resume':
              return http.Response(jsonEncode({'token': signedIn}), 201);
            case '/v1/auth/logout':
              return http.Response('', 204);
            case '/v1/user/profile':
              return http.Response(
                jsonEncode({
                  'person_id': signedIn,
                  'name': signedIn,
                  'groups': [],
                  'operations': [],
                  'expires_at': 0,
                }),
                200,
              );
            case '/v1/user/oo-preferences':
              expectSync(request.url.query, isEmpty);
              expectSync(token, 'Bearer $signedIn');
              if (request.method == 'PUT') {
                if (refuseWrite) {
                  return http.Response('Preferences unavailable', 503);
                }
                final settings = jsonDecode(request.body) as Map;
                expectSync(settings, isNot(contains('assets')));
                records[signedIn] = settings;
              }
              return http.Response(
                jsonEncode({'settings': records[signedIn]}),
                200,
              );
            default:
              return http.Response('', 403);
          }
        });
        addTearDown(() {
          OoRouteLimits.current = const OoRouteLimits();
          OoArtLimits.current = const OoArtLimits();
        });

        MissionBoard newBoard() => MissionBoard(
          apiOrigin: Uri.parse('https://gateway.example'),
          client: client,
          webConfig: deployment,
          webAppearance: appearance,
          pollInterval: deployment.limits.refresh.runs,
          limits: deployment.limits,
        );
        Future<void> resume(MissionBoard board) async {
          unawaited(board.resumeSignIn());
          await tester.pumpAndSettle();
          expect(board.accessToken, signedIn);
          expect(board.resuming, isFalse);
        }

        Future<void> changeField(String label, String value) async {
          final field = find.widgetWithText(flutter.TextField, label);
          await tester.ensureVisible(field);
          await tester.enterText(field, value);
          await tester.pumpAndSettle();
        }

        Future<void> save() async {
          final button = find.text('Save settings');
          await tester.ensureVisible(button);
          await tester.tap(button);
          await tester.pumpAndSettle();
        }

        final first = newBoard();
        addTearDown(first.dispose);
        await resume(first);
        expect(first.themeId, 'dusk');
        expect(first.limits.pages.audit, 40);
        first.setThemeId('black-ops');
        first.setBackdrop(false);
        await show(tester, OperatorPreferences(board: first));
        await changeField('Theme', 'red-file');
        await changeField('Audit records shown', '55');
        refuseWrite = true;
        await save();
        expect(find.textContaining('Not saved'), findsOneWidget);
        expect(records, isEmpty);
        refuseWrite = false;
        await save();
        expect(find.textContaining('Reload Outer Office'), findsOneWidget);
        expect((records['alice'] as Map)['appearance'], {'theme': 'red-file'});
        expect((records['alice'] as Map)['pages'], {'audit': 55});
        expect(first.themeId, 'black-ops');

        await tester.pumpWidget(const SizedBox.shrink());
        final reloaded = newBoard();
        addTearDown(reloaded.dispose);
        await resume(reloaded);
        expect(reloaded.themeId, 'red-file');
        expect(reloaded.backdrop, isFalse);
        expect(reloaded.limits.pages.audit, 55);
        expect(reloaded.webChatSettings?.width, 430);
        expect(reloaded.pollInterval, isNull);
        expect(OoRouteLimits.current.textBytes, 512);
        expect(OoArtLimits.current.maxWidth, 400);
        await show(tester, OperatorPreferences(board: reloaded));
        expect(find.text('55'), findsOneWidget);

        await tester.pumpWidget(const SizedBox.shrink());
        await reloaded.logout();
        expect(reloaded.themeId, 'dusk');
        signedIn = 'bob';
        await resume(reloaded);
        expect(reloaded.themeId, 'dusk');
        expect(reloaded.limits.pages.audit, 40);
        expect(reloaded.backdrop, isTrue);
        await show(tester, OperatorPreferences(board: reloaded));
        await changeField('Audit records shown', '60');
        await save();
        expect((records['alice'] as Map)['pages'], {'audit': 55});
        expect((records['bob'] as Map)['pages'], {'audit': 60});
      },
    );

    testWidgets('says so when a file cannot be read', (tester) async {
      await show(
        tester,
        OoSettingsSection(read: () => '[oo\n', path: 'ai6.cfg'),
      );
      expect(find.textContaining('cannot be shown'), findsOneWidget);
    });
  });
}
