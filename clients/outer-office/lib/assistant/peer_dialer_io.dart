import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'agent_connector.dart' show AgentRefused;
import 'agent_sources.dart';
import 'hand_agents.dart';

/// The program that speaks the peer link for the desktop app.
const dialerProgram = 'ai6ctl';

/// The environment variable that names the program, beating the places it is looked for.
const dialerProgramEnv = 'AI6CTL';

/// The environment variable `ai6ctl` reads the app's identity and trust store directory from.
const peerHomeEnv = 'AGENTIC_PEER_HOME';

/// Where `ai6ctl` is: the file `AI6CTL` names, else one beside this app's own executable, and
/// only when [fromPath] (`[oo.agents] ai6ctl_from_path`) the first on `PATH`: a program of that
/// name earlier on `PATH` would run with the app's agent keys. Null when there is none.
String? findDialerProgram({
  bool fromPath = false,
  required Map<String, String> environment,
  required String executableDirectory,
  required String operatingSystem,
  required bool Function(String path) exists,
}) {
  final windows = operatingSystem == 'windows';
  final separator = windows ? r'\' : '/';
  final file = windows ? '$dialerProgram.exe' : dialerProgram;
  final named = environment[dialerProgramEnv];
  if (named != null && named.isNotEmpty) return exists(named) ? named : null;
  final beside = '$executableDirectory$separator$file';
  if (exists(beside)) return beside;
  if (!fromPath) return null;
  final path = environment['PATH'] ?? environment['Path'] ?? '';
  for (final directory in path.split(windows ? ';' : ':')) {
    if (directory.isEmpty) continue;
    final candidate = '$directory$separator$file';
    if (exists(candidate)) return candidate;
  }
  return null;
}

/// The directory that holds the app's identity and the keys it paired: under the user's local
/// application data, next to nothing another program reads. The same folder serves every agent,
/// so one pairing is one key.
String peerHomeFor(Map<String, String> environment, String operatingSystem) {
  final windows = operatingSystem == 'windows';
  final separator = windows ? r'\' : '/';
  String? set(String name) {
    final value = environment[name];
    return value == null || value.isEmpty ? null : value;
  }

  final home = set('HOME') ?? set('USERPROFILE') ?? '.';
  final base = windows
      ? (set('LOCALAPPDATA') ?? '$home${separator}AppData${separator}Local')
      : (set('XDG_DATA_HOME') ?? '$home$separator.local${separator}share');
  return '$base${separator}outer-office${separator}agent-links';
}

/// Starts a program with [arguments] and [environment], as `Process.start` does.
typedef StartChild = Future<Process> Function(
  String executable,
  List<String> arguments, {
  required Map<String, String> environment,
});

Future<Process> _start(
  String executable,
  List<String> arguments, {
  required Map<String, String> environment,
}) => Process.start(executable, arguments, environment: environment);

/// Makes [path] and keeps others out of it. The program is the system's own `chmod`, never one
/// found on `PATH`, and a failure is an error: the keys must not sit in a folder others can read.
Future<void> makePrivate(
  String path, {
  Future<ProcessResult> Function(String executable, List<String> arguments)
      run =
      Process.run,
  bool? windows,
}) async {
  await Directory(path).create(recursive: true);
  if (windows ?? Platform.isWindows) return;
  final ProcessResult done;
  try {
    done = await run('/bin/chmod', ['700', path]);
  } on ProcessException catch (error) {
    throw AgentRefused(
      'The app could not make its agent-links folder private: ${error.message}',
    );
  }
  if (done.exitCode != 0) {
    throw AgentRefused(
      'The app could not make its agent-links folder private (chmod exited '
      '${done.exitCode}).',
    );
  }
}

/// Dials an agent's peer link by starting `ai6ctl agent dial` (or `agent pair`) as a child and
/// speaking ACP over its standard input and output. The child proves the key and refuses any
/// that is not the one pinned; this class writes no cryptography. A PIN goes to the child's
/// standard input only, and is not kept.
class ChildPeerDialer implements PeerDialer {
  ChildPeerDialer({
    required this.program,
    required this.home,
    this.start = _start,
    this.prepareHome = makePrivate,
    this.connectTimeout = const Duration(seconds: 30),
    this.pairTimeout = const Duration(minutes: 2),
  });

  /// The program to run, or null when none was found.
  final String? Function() program;

  /// The directory of the app's identity and trust store, given to the child as
  /// [peerHomeEnv].
  final String home;
  final StartChild start;
  final Future<void> Function(String path) prepareHome;

  /// How long the child has to connect and prove the key.
  final Duration connectTimeout;

  /// How long pairing may take.
  final Duration pairTimeout;

  Future<Process> _child(List<String> arguments) async {
    final executable = program();
    if (executable == null) {
      throw const AgentRefused(
        'This app cannot find ai6ctl, which it uses to open a peer link. '
        'Put it beside the app, or name it in AI6CTL (your deployment can also '
        'allow PATH with oo.agents.ai6ctl_from_path).',
      );
    }
    await prepareHome(home);
    try {
      return await start(
        executable,
        arguments,
        environment: {peerHomeEnv: home},
      );
    } on ProcessException catch (error) {
      throw AgentRefused('ai6ctl could not start: ${error.message}');
    }
  }

  @override
  Future<PeerConnection> dial(
    Uri url, {
    String? expectedPeer,
    String? pin,
  }) async {
    if (pin != null) return _pair(url, pin);
    if (expectedPeer == null) {
      throw const AgentRefused(
        'This agent\'s key is not pinned yet. Pair it with its PIN, or give '
        'its peer ID, before connecting.',
      );
    }
    return _connect(url, expectedPeer);
  }

  Future<PeerConnection> _pair(Uri url, String pin) async {
    final child = await _child(['agent', 'pair', url.toString()]);
    // The PIN is the child's to read from standard input, once; nothing here keeps it.
    child.stdin.writeln(pin);
    unawaited(child.stdin.close().catchError((Object _) {}));
    final said = _Said(child);
    final peers = <String>[];
    final lines = child.stdout
        .transform(utf8.decoder)
        .transform(const LineSplitter())
        .listen((line) {
          if (line.trim().isNotEmpty) peers.add(line.trim());
        });
    final int code;
    try {
      code = await child.exitCode.timeout(pairTimeout);
    } on TimeoutException {
      child.kill();
      throw const AgentRefused('Pairing took too long, so it was stopped.');
    } finally {
      await lines.cancel();
    }
    if (code != 0 || peers.isEmpty) {
      throw AgentRefused(
        'Pairing did not finish: ${said.last ?? 'the agent did not accept the PIN'}.',
      );
    }
    return PeerConnection(
      peerId: peers.first,
      connection: const _Ended(),
      paired: true,
    );
  }

  Future<PeerConnection> _connect(Uri url, String expectedPeer) async {
    final child = await _child([
      'agent',
      'dial',
      url.toString(),
      '--peer',
      expectedPeer,
    ]);
    final connection = _ChildConnection(child);
    final proved = await connection.proved.timeout(
      connectTimeout,
      onTimeout: () {
        unawaited(connection.close());
        return null;
      },
    );
    if (proved == null) {
      await connection.close();
      throw AgentRefused(
        'The agent was not reached, or did not prove the key you pinned: '
        '${connection.said.last ?? 'no answer'}.',
      );
    }
    return PeerConnection(peerId: proved, connection: connection);
  }
}

/// What a child said on standard error, the last line kept.
class _Said {
  _Said(Process child, {this.onLine}) {
    child.stderr.transform(utf8.decoder).transform(const LineSplitter()).listen(
      (line) {
        if (line.trim().isEmpty) return;
        last = line.trim();
        onLine?.call(last!);
      },
      onError: (Object _) {},
    );
  }

  final void Function(String line)? onLine;

  String? last;
}

/// An agent behind a child `ai6ctl agent dial`: one ACP message to a line.
class _ChildConnection implements AgentConnection {
  _ChildConnection(this._child) {
    said = _Said(_child, onLine: _line);
    _lines = _child.stdout
        .transform(utf8.decoder)
        .transform(const LineSplitter())
        .listen(
          (line) {
            if (line.isNotEmpty && !_out.isClosed) _out.add(line);
          },
          onDone: () => unawaited(_out.close()),
          onError: (Object _) {},
        );
    unawaited(
      _child.exitCode.then((_) {
        if (!_proved.isCompleted) _proved.complete(null);
        if (!_closed.isCompleted) _closed.complete(_byPage ? 'page' : 'agent');
      }),
    );
  }

  final Process _child;
  late final _Said said;
  final _out = StreamController<String>();
  final _proved = Completer<String?>();
  final _closed = Completer<String>();
  late final StreamSubscription<String> _lines;
  bool _byPage = false;

  /// The key the child proved ("connected to KEY" on its standard error), or null when it ended
  /// without proving one.
  Future<String?> get proved => _proved.future;

  void _line(String line) {
    const marker = 'connected to ';
    if (line.startsWith(marker) && !_proved.isCompleted) {
      _proved.complete(line.substring(marker.length).trim());
    }
  }

  @override
  Stream<String> get messages => _out.stream;

  @override
  Future<void> send(String message) async {
    _child.stdin.writeln(message);
    await _child.stdin.flush();
  }

  @override
  Future<void> close() async {
    _byPage = true;
    try {
      await _child.stdin.close();
    } on Object {
      // Already gone.
    }
    _child.kill();
    await _lines.cancel();
    if (!_out.isClosed) unawaited(_out.close());
  }

  @override
  Future<String> get closed => _closed.future;
}

/// A connection that has already ended: what a pairing leaves.
class _Ended implements AgentConnection {
  const _Ended();

  @override
  Stream<String> get messages => const Stream.empty();

  @override
  Future<void> send(String message) async {}

  @override
  Future<void> close() async {}

  @override
  Future<String> get closed async => 'page';
}

/// The dialer of the desktop app: [ChildPeerDialer] with the program found as
/// [findDialerProgram] says and the directory [peerHomeFor] names.
PeerDialer peerDialer({bool ai6ctlFromPath = false, String? person}) =>
    ChildPeerDialer(
      program: () => findDialerProgram(
        fromPath: ai6ctlFromPath,
        environment: Platform.environment,
        executableDirectory: File(Platform.resolvedExecutable).parent.path,
        operatingSystem: Platform.operatingSystem,
        exists: (path) => File(path).existsSync(),
      ),
      home: peerHomeFor(Platform.environment, Platform.operatingSystem),
    );
