import 'dart:async';
import 'dart:convert';

import 'assistant_controller.dart';
import 'assistant_panel.dart' show moneypennyPrompts;
import 'chat_commands.dart';

/// The label the chat shows over the preview's scripted conversation.
const demoConversationLabel = 'Sample conversation — demo';

/// Moneypenny in the preview (`OO_DEMO=true`): a scripted conversation that answers the
/// quick questions from canned replies, everything else with one fallback, and reaches no
/// network. Confirm, Cancel and form submissions change nothing; her page cards open their
/// pages, which only read.
///
/// Only the preview builds it; a signed-in app always talks to Universal Exports.
class DemoAssistantChannel implements AssistantChannel {
  DemoAssistantChannel({this.replyDelay = const Duration(milliseconds: 600)});

  /// How long she seems to think before a reply, so the busy state shows.
  final Duration replyDelay;

  final _incoming = StreamController<String>();
  final _timers = <Timer>[];
  var _clock = 0.0;
  var _ownAgent = false;
  var _mode = 'manual';
  var _model = 'sonnet';
  var _effort = 'medium';

  /// What the sample agent offers: a model and an effort to pick, as ACP config options.
  Map<String, Object?> _agentOptions() => {
    'model': _model,
    'effort': _effort,
    'config_options': [
      {
        'id': 'model',
        'name': 'Model',
        'category': 'model',
        'currentValue': _model,
        'options': [
          {'value': 'sonnet', 'name': 'Sonnet'},
          {'value': 'opus', 'name': 'Opus'},
        ],
      },
      {
        'id': 'effort',
        'name': 'Effort',
        'category': 'thought_level',
        'currentValue': _effort,
        'options': [
          {'value': 'low', 'name': 'Low'},
          {'value': 'medium', 'name': 'Medium'},
          {'value': 'high', 'name': 'High'},
        ],
      },
    ],
    'mode_ids': const <String>[],
  };

  /// A conversation on the sample agent: a tool request waiting and a proposal, both samples.
  List<Map<String, Object?>> _ownAgentSample() => [
    _entry(
      'notice',
      'Sample: this agent is a stand-in. The request and the proposal below are '
          'examples, and nothing runs.',
    ),
    _entry('permission', 'Run the project tests', {
      'id': 'demo-permission',
      'title': 'Run the project tests',
      'kind': 'execute',
      'input': 'cargo test --workspace',
      'status': 'pending',
      'allow_label': 'Allow once',
      'refuse_label': 'Refuse',
      'expires_at': DateTime.now().millisecondsSinceEpoch / 1000 + 120,
    }),
    _entry('proposal', '', {
      'id': 'demo-own-proposal',
      'status': 'pending',
      'summary': 'Sample: raise station-control-01 to 6 Missions',
      'request': {
        'method': 'PUT',
        'path': '/v1/stations/station-control-01/settings',
        'body': {'capacity': 6},
      },
      'needs': {'action': 'station.configure', 'on': 'station-control-01'},
      'read': [
        {'tool': 'board', 'ids': <String, Object?>{}},
      ],
    }),
  ];

  @override
  Stream<String> get incoming => _incoming.stream;

  void _say(Map<String, Object?> frame) {
    if (!_incoming.isClosed) _incoming.add(jsonEncode(frame));
  }

  Map<String, Object?> _entry(
    String role,
    String text, [
    Map<String, Object?>? data,
  ]) => {'role': role, 'text': text, 'at': ++_clock, 'data': ?data};

  void _add(Map<String, Object?> entry) =>
      _say({'type': 'entry', 'entry': entry});

  @override
  void send(String frame) {
    final Map<Object?, Object?> message;
    try {
      message = jsonDecode(frame) as Map;
    } on Object {
      return;
    }
    switch (message['type']) {
      case 'hello' || 'new':
        final runner = message['runner'];
        _ownAgent = runner is Map && runner['kind'] == 'own_agent';
        _mode = 'manual';
        _model = 'sonnet';
        _effort = 'medium';
        _say({
          'type': 'ready',
          'conversation': 'demo',
          'busy': false,
          'entries': _ownAgent ? _ownAgentSample() : const [],
          if (_ownAgent) ...{
            'runner': runner,
            'link': 'connected',
            'permission_mode': _mode,
            'agent_options': _agentOptions(),
          },
        });
      case 'set_mode':
        _mode = '${message['mode']}';
        _say({'type': 'permission_mode', 'permission_mode': _mode});
      case 'set_config_option':
        if (message['config_id'] == 'model') _model = '${message['value']}';
        if (message['config_id'] == 'effort') _effort = '${message['value']}';
        _say({'type': 'agent_options', 'agent_options': _agentOptions()});
      case 'permission':
        _say({
          'type': 'permission',
          'permission': {
            'id': 'demo-permission',
            'status': message['allow'] == true ? 'allowed' : 'refused',
          },
        });
      case 'message':
        final text = '${message['text'] ?? ''}'.trim();
        _add(_entry('person', text));
        _say({'type': 'busy', 'busy': true});
        _timers.add(
          Timer(replyDelay, () {
            for (final entry in _reply(text)) {
              _add(entry);
            }
            _say({'type': 'busy', 'busy': false});
          }),
        );
      case 'interrupt':
        for (final timer in _timers) {
          timer.cancel();
        }
        _timers.clear();
        _add(_entry('notice', 'Stopped.'));
        _say({'type': 'busy', 'busy': false});
      case 'confirm' || 'cancel' || 'submit':
        _add(_entry('notice', 'This is the demo: nothing was changed.'));
    }
  }

  /// Her answer to [text]: the canned reply of a quick question, else the fallback.
  List<Map<String, Object?>> _reply(String text) {
    final [attention, summary, dark] = moneypennyPrompts;
    if (text == attention) {
      return [
        _entry('tools', 'mcp__moneypenny__board'),
        _entry(
          'moneypenny',
          'Three things: Run **preview-run-008** of mission-007 is blocked '
              'on green ink, a brief for Operation G is held for review, and '
              '**station-remote-02** is dark. Its Missions wait for placement; I can '
              'raise station-control-01\'s capacity so they run there.',
        ),
        _entry('navigation', 'The blocked Runs of Operation G', {
          'id': 'demo-nav-blocked',
          'route': {'page': 'runs', 'operation_id': 'G', 'state': 'blocked'},
          'label': 'The blocked Runs of Operation G',
        }),
        _entry('proposal', '', {
          'id': 'demo-proposal',
          'status': 'pending',
          'summary': 'Raise station-control-01 to 6 Missions',
          'request': {
            'method': 'PUT',
            'path': '/v1/stations/station-control-01/settings',
            'body': {'capacity': 6},
          },
          'needs': {'action': 'station.configure', 'on': 'station-control-01'},
          'read': [
            {'tool': 'board', 'ids': <String, Object?>{}},
            {
              'tool': 'station_settings',
              'ids': {'station_id': 'station-control-01'},
            },
          ],
          'opens': 'app:/stations?station_id=station-control-01&tab=settings',
        }),
      ];
    }
    if (text == summary) {
      return [
        _entry('tools', 'mcp__moneypenny__board, mcp__moneypenny__missions'),
        _entry(
          'moneypenny',
          'Operation G has one Mission on the board, mission-007, on its second '
              'attempt at station-control-01; one of its Runs is working and one '
              'is blocked. Operation L\'s mission-021 is done.',
        ),
        _entry('view', '', {
          'id': 'demo-view',
          'view': {
            'messages': [
              {
                'version': '1.0',
                'createSurface': {
                  'surfaceId': 'demo_board',
                  'catalogId': 'dev.coqui.ai6/views/1.0',
                  'components': [
                    {
                      'id': 'root',
                      'component': 'Ai6View',
                      'title': 'The board by Station',
                      'children': ['tbl_stations', 'chart_runs'],
                    },
                    {
                      'id': 'tbl_stations',
                      'component': 'Ai6Table',
                      'columns': ['Station', 'Running', 'Capacity', 'Healthy'],
                      'rows': [
                        ['station-control-01', 2, 4, true],
                        ['station-remote-02', 0, 4, false],
                      ],
                    },
                    {
                      'id': 'chart_runs',
                      'component': 'Ai6Chart',
                      'chart': 'bar',
                      'title': 'Runs by state',
                      'y_label': 'Runs',
                      'series': [
                        {
                          'name': 'Runs',
                          'points': [
                            {'x': 'working', 'y': 1},
                            {'x': 'blocked', 'y': 1},
                            {'x': 'done', 'y': 1},
                          ],
                        },
                      ],
                    },
                  ],
                },
              },
            ],
          },
        }),
        _entry('view', '', {'id': 'demo-view-g', 'view': _operationG}),
        // The records she summarised.
        _entry('navigation', 'The Missions of Operation G I summarised', {
          'id': 'demo-nav-g',
          'route': {'page': 'missions', 'operation_id': 'G'},
          'label': 'The Missions of Operation G I summarised',
        }),
      ];
    }
    if (text == dark) {
      return [
        _entry('tools', 'mcp__moneypenny__stations'),
        _entry(
          'moneypenny',
          'One: **station-remote-02** stopped checking in. It serves Operation L; '
              'see [its card](app:/stations?station_id=station-remote-02).',
        ),
        _entry('navigation', 'station-remote-02 on the Stations page', {
          'id': 'demo-nav-dark',
          'route': {'page': 'stations', 'station_id': 'station-remote-02'},
          'label': 'station-remote-02 on the Stations page',
        }),
      ];
    }
    return [
      _entry(
        'moneypenny',
        'This is the demo, so I only know the sample questions: '
            '${moneypennyPrompts.map((prompt) => '"$prompt"').join(', ')}. Signed in '
            'to Universal Exports I answer from AI6\'s records.',
      ),
    ];
  }

  /// Operation G as the sample's second view: its runs as a schedule, where it runs as a
  /// graph, Missions by state and Runs by Station as charts, and a drawing.
  static const Map<String, Object?> _operationG = {
    'messages': [
      {
        'version': '1.0',
        'createSurface': {
          'surfaceId': 'demo_operation_g',
          'catalogId': 'dev.coqui.ai6/views/1.0',
          'components': [
            {
              'id': 'root',
              'component': 'Ai6View',
              'title': 'Operation G',
              'children': [
                'sched_runs',
                'graph_where',
                'chart_missions',
                'chart_station_runs',
                'svg_handoff',
              ],
            },
            {
              'id': 'sched_runs',
              'component': 'Ai6Schedule',
              'title': 'Runs of mission-007',
              'rows': [
                {
                  'label': 'run 1',
                  'start': '2026-10-29T08:00:00Z',
                  'end': '2026-10-29T08:40:00Z',
                  'state': 'failed',
                  'link': 'app:/missions?operation_id=G&mission_id=mission-007',
                },
                {
                  'label': 'run 2',
                  'start': '2026-10-29T08:45:00Z',
                  'end': '2026-10-29T09:30:00Z',
                  'state': 'working',
                },
              ],
            },
            {
              'id': 'graph_where',
              'component': 'Ai6Graph',
              'title': 'Where G runs',
              'nodes': [
                {'id': 'G', 'label': 'Operation G', 'kind': 'operation'},
                {
                  'id': 'control',
                  'label': 'station-control-01',
                  'kind': 'station',
                  'state': 'working',
                  'link': 'app:/stations?station_id=station-control-01',
                },
                {'id': 'build', 'label': 'build-box', 'kind': 'theater'},
                {
                  'id': 'mission',
                  'label': 'mission-007',
                  'kind': 'mission',
                  'state': 'blocked',
                },
              ],
              'edges': [
                {'from': 'G', 'to': 'control'},
                {'from': 'control', 'to': 'build', 'label': 'ssh'},
                {'from': 'build', 'to': 'mission'},
              ],
            },
            {
              'id': 'chart_missions',
              'component': 'Ai6Chart',
              'chart': 'bar',
              'stacked': true,
              'title': 'Missions by state',
              'x_label': 'Operation',
              'series': [
                {
                  'name': 'done',
                  'points': [
                    {'x': 'G', 'y': 4},
                    {'x': 'L', 'y': 1},
                  ],
                },
                {
                  'name': 'working',
                  'points': [
                    {'x': 'G', 'y': 1},
                  ],
                },
                {
                  'name': 'blocked',
                  'points': [
                    {'x': 'G', 'y': 1},
                  ],
                },
              ],
            },
            {
              'id': 'chart_station_runs',
              'component': 'Ai6Chart',
              'chart': 'pie',
              'title': 'Runs by Station',
              'series': [
                {
                  'name': 'Runs',
                  'points': [
                    {'x': 'station-control-01', 'y': 2},
                    {'x': 'station-remote-02', 'y': 1},
                  ],
                },
              ],
            },
            {
              'id': 'svg_handoff',
              'component': 'Ai6Svg',
              'title': 'station-control-01 hands mission-007 to build-box',
              'svg':
                  '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 240 80">'
                  '<title>station-control-01 hands mission-007 to build-box</title>'
                  '<rect x="10" y="20" width="80" height="40" rx="6" fill="none" '
                  'stroke="currentColor"/>'
                  '<text x="50" y="45" text-anchor="middle" fill="currentColor" '
                  'font-size="12">control-01</text>'
                  '<line x1="90" y1="40" x2="150" y2="40" stroke="currentColor" '
                  'stroke-width="2"/>'
                  '<rect x="150" y="20" width="80" height="40" rx="6" fill="none" '
                  'stroke="currentColor"/>'
                  '<text x="190" y="45" text-anchor="middle" fill="currentColor" '
                  'font-size="12">build-box</text>'
                  '</svg>',
            },
          ],
        },
      },
    ],
  };

  @override
  Future<void> close() async {
    for (final timer in _timers) {
      timer.cancel();
    }
    _timers.clear();
    await _incoming.close();
  }
}

/// The commands the preview's composer offers after `/`: samples, which run nothing.
class DemoCommands implements ChatCommands {
  const DemoCommands();

  @override
  Future<List<ChatCommand>> load({String? conversation}) async => const [
    ChatCommand(
      name: 'report-writer',
      description: 'Writes up what the board shows as a short report.',
      argumentHint: '[period]',
    ),
    ChatCommand(
      name: 'charts',
      description: 'Draws a chart of a Mission or Station metric.',
      argumentHint: '[metric]',
    ),
    ChatCommand(
      name: 'compact',
      description: 'Shrinks the conversation so far.',
      source: 'harness',
    ),
  ];
}
