import 'dart:io';
import 'dart:typed_data';

import 'package:crypto/crypto.dart';

// coqui-peer-noise's JavaScript binding at the revision named by Cargo.lock.
const _revision = 'ed93715e900b68b040db6e8f8dcdf1a60a38b182';
const _source = 'bindings/js/coqui-peer-noise/src/index.mjs';
const _digest =
    'a33f5f097051c8abd441a1bc4539f13686b401c2c93c17c5daa8c778fe2410f7';

Future<void> main() async {
  try {
    await prepareBrowserNoise();
  } on Object catch (error) {
    stderr.writeln('Could not prepare browser Noise: $error');
    exitCode = 1;
  }
}

/// Stages the pinned public module for same-origin loading in the web build.
Future<void> prepareBrowserNoise() async {
  final output = File('web/coqui_peer_noise.js');
  if (await output.exists() && _verified(await output.readAsBytes())) return;

  final checkout = Platform.environment['AI6_BROWSER_NOISE_CHECKOUT'];
  final Uint8List bytes;
  if (checkout != null) {
    final source = await Process.run('git', [
      '-C',
      checkout,
      'show',
      '$_revision:$_source',
    ], stdoutEncoding: null);
    if (source.exitCode != 0) {
      throw StateError('The local checkout does not contain $_revision.');
    }
    bytes = Uint8List.fromList(source.stdout as List<int>);
  } else {
    final deps = Platform.environment['AI6_SDK_DEPS'];
    if (deps == null) {
      throw StateError(
        'Load the locked SDK or set AI6_BROWSER_NOISE_CHECKOUT.',
      );
    }
    bytes = await File('$deps/crates/coqui-peer-noise-0.0.0-alpha.0/$_source')
        .readAsBytes();
  }
  if (!_verified(bytes)) {
    throw StateError('The pinned module failed its SHA-256 check.');
  }
  await output.writeAsBytes(bytes);
  stdout.writeln('Prepared the pinned browser Noise module.');
}

bool _verified(List<int> bytes) => sha256.convert(bytes).toString() == _digest;
