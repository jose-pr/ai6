import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:outer_office/assistant/agent_connector.dart';
import 'package:outer_office/assistant/hand_agents.dart';
import 'package:outer_office/assistant/peer_dialer_io.dart';
import 'package:outer_office/settings/oo_config.dart';

/// A child `ai6ctl`: what the app wrote to its standard input is kept, and the test says what it
/// writes and when it ends.
class _Child implements Process {
  final written = StringBuffer();
  final _in = StreamController<List<int>>();
  final _out = StreamController<List<int>>();
  final _err = StreamController<List<int>>();
  final _exit = Completer<int>();
  bool killed = false;

  _Child() {
    _in.stream.listen((bytes) => written.write(utf8.decode(bytes)));
  }

  void out(String line) => _out.add(utf8.encode('$line\n'));
  void err(String line) => _err.add(utf8.encode('$line\n'));

  void end(int code) {
    unawaited(_out.close());
    unawaited(_err.close());
    if (!_exit.isCompleted) _exit.complete(code);
  }

  @override
  late final IOSink stdin = IOSink(_in.sink);

  @override
  Stream<List<int>> get stdout => _out.stream;

  @override
  Stream<List<int>> get stderr => _err.stream;

  @override
  Future<int> get exitCode => _exit.future;

  @override
  int get pid => 1;

  @override
  bool kill([ProcessSignal signal = ProcessSignal.sigterm]) {
    killed = true;
    end(-1);
    return true;
  }
}

class _Starts {
  final started =
      <({String exe, List<String> args, Map<String, String> env})>[];
  late _Child child;

  Future<Process> call(
    String exe,
    List<String> args, {
    required Map<String, String> environment,
  }) async {
    started.add((exe: exe, args: args, env: environment));
    return child;
  }
}

ChildPeerDialer _dialer(_Starts starts, {String? program = '/opt/ai6ctl'}) =>
    ChildPeerDialer(
      program: () => program,
      home: '/state/agent-links',
      start: starts.call,
      prepareHome: (_) async {},
      connectTimeout: const Duration(seconds: 5),
      pairTimeout: const Duration(seconds: 5),
    );

final _url = Uri.parse('wss://host.example/agent');

void main() {
  group('the desktop dialer', () {
    test('pairing gives the PIN to the child on standard input only, and '
        'returns the key it printed', () async {
      final starts = _Starts()..child = _Child();
      final pairing = _dialer(starts).dial(_url, pin: 'ABCD-1234');
      await Future<void>.delayed(Duration.zero);
      starts.child
        ..out('sha256:agent-key')
        ..end(0);
      final link = await pairing;

      final run = starts.started.single;
      expect(run.exe, '/opt/ai6ctl');
      expect(run.args, ['agent', 'pair', _url.toString()]);
      expect(run.env, {'AGENTIC_PEER_HOME': '/state/agent-links'});
      // The PIN is in no argument and no environment variable: only the child's input.
      expect(run.args.join(' '), isNot(contains('ABCD-1234')));
      expect(run.env.values.join(' '), isNot(contains('ABCD-1234')));
      expect(starts.child.written.toString(), 'ABCD-1234\n');
      expect(link.peerId, 'sha256:agent-key');
      expect(link.paired, isTrue);
    });

    test('a pairing the child refuses says what it said', () async {
      final starts = _Starts()..child = _Child();
      final pairing = _dialer(starts).dial(_url, pin: 'WRONG');
      await Future<void>.delayed(Duration.zero);
      starts.child
        ..err('that is not a PIN')
        ..end(1);
      await expectLater(
        pairing,
        throwsA(
          isA<AgentRefused>().having(
            (e) => e.reason,
            'reason',
            contains('that is not a PIN'),
          ),
        ),
      );
    });

    test('connecting dials with the pinned key, and the connection is the '
        'child\'s lines once the child says it proved it', () async {
      final starts = _Starts()..child = _Child();
      final dialing = _dialer(starts).dial(_url, expectedPeer: 'sha256:pinned');
      await Future<void>.delayed(Duration.zero);
      // Nothing is a connection until the child has proved the key.
      starts.child.err('this side\'s peer ID: sha256:mine');
      starts.child.err('connected to sha256:pinned');
      final link = await dialing;

      final run = starts.started.single;
      expect(run.args, [
        'agent',
        'dial',
        _url.toString(),
        '--peer',
        'sha256:pinned',
      ]);
      expect(run.env, {'AGENTIC_PEER_HOME': '/state/agent-links'});
      expect(link.peerId, 'sha256:pinned');
      final heard = <String>[];
      link.connection.messages.listen(heard.add);
      starts.child.out('{"jsonrpc":"2.0","id":1,"result":{}}');
      await link.connection.send(
        '{"jsonrpc":"2.0","id":1,"method":"initialize"}',
      );
      await Future<void>.delayed(Duration.zero);
      expect(heard, ['{"jsonrpc":"2.0","id":1,"result":{}}']);
      expect(
        starts.child.written.toString(),
        '{"jsonrpc":"2.0","id":1,"method":"initialize"}\n',
      );
      await link.connection.close();
      expect(starts.child.killed, isTrue);
      expect(await link.connection.closed, 'page');
    });

    test('a child that ends before proving the key is a refusal with its '
        'words, and no connection', () async {
      final starts = _Starts()..child = _Child();
      final dialing = _dialer(starts).dial(_url, expectedPeer: 'sha256:pinned');
      await Future<void>.delayed(Duration.zero);
      starts.child
        ..err('ai6ctl: the remote did not prove itself: key is not accepted')
        ..end(1);
      await expectLater(
        dialing,
        throwsA(
          isA<AgentRefused>().having(
            (e) => e.reason,
            'reason',
            contains('did not prove itself'),
          ),
        ),
      );
    });

    test('an entry with no pinned key is not dialed', () async {
      final starts = _Starts()..child = _Child();
      await expectLater(
        _dialer(starts).dial(_url),
        throwsA(isA<AgentRefused>()),
      );
      expect(starts.started, isEmpty);
    });

    test('without ai6ctl it says where it looked', () async {
      final starts = _Starts()..child = _Child();
      await expectLater(
        _dialer(starts, program: null).dial(_url, expectedPeer: 'sha256:k'),
        throwsA(
          isA<AgentRefused>().having(
            (e) => e.reason,
            'reason',
            contains('AI6CTL'),
          ),
        ),
      );
    });

    test('a key other than the pinned one is refused by the hand agents, '
        'whatever the child reports', () async {
      final starts = _Starts()..child = _Child();
      final hand = HandAgents(
        dialer: _dialer(starts),
        settings: const AgentSettings(),
        web: false,
      );
      final entry = await hand.add(
        label: 'Lab',
        url: _url.toString(),
        peerId: 'sha256:pinned',
      );
      final connecting = hand.connect(entry);
      await Future<void>.delayed(Duration.zero);
      starts.child.err('connected to sha256:someone-else');
      await expectLater(connecting, throwsA(isA<AgentRefused>()));
      expect(starts.child.killed, isTrue);
    });
  });

  group('where the program is and where the keys live', () {
    bool only(Set<String> files, String path) => files.contains(path);

    test('AI6CTL, then beside the app, then PATH when allowed', () {
      String? find(Map<String, String> env, Set<String> files) =>
          findDialerProgram(
            fromPath: true,
            environment: env,
            executableDirectory: '/app',
            operatingSystem: 'linux',
            exists: (path) => only(files, path),
          );
      expect(
        find(
          {'AI6CTL': '/x/ai6ctl', 'PATH': '/bin'},
          {'/x/ai6ctl', '/app/ai6ctl', '/bin/ai6ctl'},
        ),
        '/x/ai6ctl',
      );
      expect(
        find({'PATH': '/bin'}, {'/app/ai6ctl', '/bin/ai6ctl'}),
        '/app/ai6ctl',
      );
      expect(find({'PATH': '/usr/bin:/bin'}, {'/bin/ai6ctl'}), '/bin/ai6ctl');
      expect(find({'PATH': '/bin'}, {}), isNull);
      // A named file that is not there is not replaced by a guess.
      expect(find({'AI6CTL': '/gone'}, {'/app/ai6ctl'}), isNull);
    });

    test('PATH is looked in only when the deployment allows it', () {
      String? find({required bool fromPath}) => findDialerProgram(
        fromPath: fromPath,
        environment: {'PATH': '/bin'},
        executableDirectory: '/app',
        operatingSystem: 'linux',
        exists: (path) => path == '/bin/ai6ctl',
      );
      expect(find(fromPath: false), isNull);
      expect(find(fromPath: true), '/bin/ai6ctl');
    });

    test('the keys folder is made private by the system chmod, and a '
        'failure is an error, not ignored', () async {
      final dir = Directory.systemTemp.createTempSync('oo-private-');
      addTearDown(() => dir.deleteSync(recursive: true));
      final ran = <List<String>>[];
      Future<ProcessResult> failing(String exe, List<String> args) async {
        ran.add([exe, ...args]);
        return ProcessResult(1, 1, '', 'denied');
      }

      await expectLater(
        makePrivate('${dir.path}/home', run: failing, windows: false),
        throwsA(isA<AgentRefused>()),
      );
      expect(ran.single, ['/bin/chmod', '700', '${dir.path}/home']);
    });

    test('on Windows it is ai6ctl.exe, beside the app first', () {
      final found = findDialerProgram(
        fromPath: true,
        environment: {'Path': r'C:\bin;C:\tools'},
        executableDirectory: r'C:\app',
        operatingSystem: 'windows',
        exists: (path) => path == r'C:\tools\ai6ctl.exe',
      );
      expect(found, r'C:\tools\ai6ctl.exe');
    });

    test('the keys live in the app\'s own folder under the user\'s data', () {
      expect(
        peerHomeFor({'HOME': '/home/me'}, 'linux'),
        '/home/me/.local/share/outer-office/agent-links',
      );
      expect(
        peerHomeFor({'HOME': '/home/me', 'XDG_DATA_HOME': '/data'}, 'linux'),
        '/data/outer-office/agent-links',
      );
      expect(
        peerHomeFor({'LOCALAPPDATA': r'C:\Users\me\AppData\Local'}, 'windows'),
        r'C:\Users\me\AppData\Local\outer-office\agent-links',
      );
    });
  });
}
