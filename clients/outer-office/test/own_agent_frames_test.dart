import 'dart:async';
import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:outer_office/assistant/assistant_controller.dart';

class _FakeChannel implements AssistantChannel {
  final _incoming = StreamController<String>.broadcast(sync: true);
  final List<Map<String, Object?>> sent = [];

  @override
  Stream<String> get incoming => _incoming.stream;

  @override
  void send(String frame) {
    sent.add((jsonDecode(frame) as Map).cast<String, Object?>());
  }

  void push(Map<String, Object?> frame) {
    _incoming.add(jsonEncode(frame));
  }

  @override
  Future<void> close() async {
    await _incoming.close();
  }
}

void main() {
  test(
    'hello omits runner when null and includes runner/from when provided',
    () {
      final chPool = _FakeChannel();
      final pool = AssistantController(token: 'tok', connect: () => chPool);
      pool.open();
      expect(chPool.sent.single, {'type': 'hello', 'token': 'tok'});
      pool.dispose();

      final chOwn = _FakeChannel();
      final own = AssistantController(
        token: 'tok',
        connect: () => chOwn,
        initialRunner: const AssistantRunner.ownAgent('link-42'),
        initialFrom: 'conv-old',
      );
      own.open();
      expect(chOwn.sent.single, {
        'type': 'hello',
        'token': 'tok',
        'runner': {'kind': 'own_agent', 'link_id': 'link-42'},
        'from': 'conv-old',
      });
      own.dispose();
    },
  );

  test('own-agent frames update runner, permission mode, agent options, append, and cards', () {
    final channel = _FakeChannel();
    final controller = AssistantController(
      token: 'tok',
      connect: () => channel,
    );
    controller.open();

    channel.push({
      'type': 'ready',
      'conversation': 'conv-1',
      'entries': const <Object>[],
      'earlier': 0,
      'busy': false,
      'runner': {'kind': 'own_agent', 'link_id': 'link-7'},
      'permission_mode': 'plan',
      'agent_options': {
        'model': 'fast',
        'effort': 'low',
        'config_options': [
          {
            'id': 'model',
            'name': 'Model',
            'category': 'model',
            'currentValue': 'fast',
            'options': [
              {'value': 'fast', 'name': 'Fast'},
              {'value': 'deep', 'name': 'Deep'},
            ],
          },
        ],
        'mode_ids': ['manual', 'plan', 'auto', 'full_access'],
        'current_mode': 'plan',
      },
    });

    expect(controller.runner.isOwnAgent, isTrue);
    expect(controller.runner.linkId, 'link-7');
    expect(controller.permissionMode, PermissionMode.plan);
    expect(controller.agentOptions.model, 'fast');
    expect(controller.agentOptions.effort, 'low');
    expect(controller.agentOptions.modeIds, [
      'manual',
      'plan',
      'auto',
      'full_access',
    ]);
    expect(controller.agentOptions.currentMode, 'plan');

    channel.push({
      'type': 'entry',
      'entry': {'role': 'moneypenny', 'text': 'Hel', 'at': 1.0},
    });
    channel.push({'type': 'append', 'text': 'lo!'});
    expect(controller.entries.single.text, 'Hello!');

    channel.push({
      'type': 'entry',
      'entry': {
        'role': 'permission',
        'text': 'Run tests',
        'at': 2.0,
        'data': {'id': 'perm-1', 'status': 'pending'},
      },
    });
    controller.answerPermission('perm-1', allow: true);
    expect(channel.sent.last, {
      'type': 'permission',
      'request': 'perm-1',
      'allow': true,
    });

    channel.push({
      'type': 'permission',
      'permission': {'id': 'perm-1', 'status': 'allowed'},
    });
    expect(controller.entries.last.data?['status'], 'allowed');

    controller.setPermissionMode(PermissionMode.auto);
    expect(channel.sent.last, {'type': 'set_mode', 'mode': 'auto'});
    channel.push({'type': 'permission_mode', 'permission_mode': 'auto'});
    expect(controller.permissionMode, PermissionMode.auto);

    controller.setConfigOption('model', 'deep');
    expect(channel.sent.last, {
      'type': 'set_config_option',
      'config_id': 'model',
      'value': 'deep',
    });
    channel.push({
      'type': 'agent_options',
      'agent_options': {'model': 'deep', 'effort': 'high'},
    });
    expect(controller.agentOptions.model, 'deep');
    expect(controller.agentOptions.effort, 'high');

    controller.startOver(
      runner: const AssistantRunner.ownAgent('link-9'),
      from: 'conv-1',
    );
    expect(channel.sent.last, {
      'type': 'new',
      'runner': {'kind': 'own_agent', 'link_id': 'link-9'},
      'from': 'conv-1',
    });

    controller.dispose();
  });
}
