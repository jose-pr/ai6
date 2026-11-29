import 'package:flutter/foundation.dart' show immutable;

/// The last window of a Sleeper that fired and what became of its Mission.
@immutable
class SleeperLast {
  const SleeperLast({
    required this.window,
    required this.missionId,
    required this.handle,
    required this.state,
    this.firedAt,
    this.reason,
  });

  /// The window's label: a scheduled one (`20261025T0300Z`), an event's (`event-...`) or one a
  /// person ran by hand (`manual-...`).
  final String window;

  /// When its brief was queued, in Unix seconds.
  final double? firedAt;
  final String missionId;
  final String handle;

  /// The Mission's state in the Registry: `new`, `held`, `claimed`, `done` or `failed`.
  final String state;

  /// What the Registry filed as the outcome's reason; written by an Agent or a person.
  final String? reason;

  factory SleeperLast.fromJson(Map<String, dynamic> json) => SleeperLast(
    window: json['window'] as String? ?? '',
    firedAt: (json['fired_at'] as num?)?.toDouble(),
    missionId: json['mission_id'] as String,
    handle: json['handle'] as String? ?? json['mission_id'] as String,
    state: json['state'] as String,
    reason: json['reason'] as String?,
  );

  /// Whether its Run has not ended: queued, held or claimed.
  bool get inFlight => const {'new', 'held', 'claimed'}.contains(state);

  /// The state as a person reads it.
  String get stateWords => switch (state) {
    'new' => 'queued',
    'held' => 'held',
    'claimed' => 'running',
    'done' => 'done',
    'failed' => 'failed',
    _ => state,
  };

  /// How the window began: `scheduled`, `by an event` or `run by hand`.
  String get startedWords => window.startsWith('manual-')
      ? 'run by hand'
      : window.startsWith('event-')
      ? 'by an event'
      : 'scheduled';
}

/// One Sleeper as the gateway lists it: its definition, its approval and its windows.
@immutable
class SleeperSummary {
  const SleeperSummary({
    required this.name,
    required this.title,
    required this.trigger,
    this.schedule = '',
    this.on,
    this.agent,
    this.role,
    this.stations = const [],
    this.standing = false,
    this.resume = false,
    this.enabled = true,
    this.authorization = 'waiting',
    this.authorizedBy,
    this.nextWindow,
    this.last,
    this.notFired,
    this.runNowWaiting = false,
  });

  final String name;
  final String title;

  /// `schedule` or `event`.
  final String trigger;

  /// Five cron fields in UTC; empty for an event order.
  final String schedule;

  /// `source:PROVIDER:EVENT`, for an event order.
  final String? on;
  final String? agent;
  final String? role;
  final List<String> stations;
  final bool standing;
  final bool resume;

  /// `false` while an operator has stopped it.
  final bool enabled;

  /// `authorized` (this exact definition), `changed` (edited since) or `waiting`.
  final String authorization;
  final String? authorizedBy;

  /// The next scheduled window in Unix seconds; `null` for an event order.
  final double? nextWindow;
  final SleeperLast? last;

  /// Why the latest scheduled window has not fired, when it has not.
  final String? notFired;

  /// Whether a run now waits for the Run in flight to be superseded.
  final bool runNowWaiting;

  factory SleeperSummary.fromJson(Map<String, dynamic> json) => SleeperSummary(
    name: json['name'] as String,
    title: json['title'] as String? ?? '',
    trigger: json['trigger'] as String? ?? 'schedule',
    schedule: json['schedule'] as String? ?? '',
    on: json['on'] as String?,
    agent: json['agent'] as String?,
    role: json['role'] as String?,
    stations: [...?(json['stations'] as List<dynamic>?)?.cast<String>()],
    standing: json['standing'] as bool? ?? false,
    resume: json['resume'] as bool? ?? false,
    enabled: json['enabled'] as bool? ?? true,
    authorization: json['authorization'] as String? ?? 'waiting',
    authorizedBy: json['authorized_by'] as String?,
    nextWindow: (json['next_window'] as num?)?.toDouble(),
    last: switch (json['last']) {
      final Map<String, dynamic> last => SleeperLast.fromJson(last),
      _ => null,
    },
    notFired: json['not_fired'] as String?,
    runNowWaiting: json['run_now_waiting'] as bool? ?? false,
  );

  bool get authorized => authorization == 'authorized';

  /// What starts it, in words: `Every day at 03:00 UTC`, or `When github reports check_failed`.
  String get triggerWords {
    if (trigger == 'event') return eventWords(on ?? '');
    return cronWords(schedule);
  }

  /// The authorization as a person reads it.
  String get authorizationWords => switch (authorization) {
    'authorized' =>
      'Authorized${authorizedBy == null ? '' : ' by $authorizedBy'}',
    'changed' => 'Edited since it was authorized',
    _ => 'Waiting for authorization',
  };
}

/// `source:github:check_failed` as `When github reports check_failed`.
String eventWords(String on) {
  final parts = on.split(':');
  if (parts.length == 3 && parts.first == 'source') {
    return 'When ${parts[1]} reports ${parts[2]}';
  }
  return on;
}

const _weekdays = [
  'Sunday',
  'Monday',
  'Tuesday',
  'Wednesday',
  'Thursday',
  'Friday',
  'Saturday',
];

/// A five-field cron expression in words, for the shapes people write most; any other is shown
/// as written, so nothing is guessed.
String cronWords(String expression) {
  final fields = expression.trim().split(RegExp(r'\s+'));
  if (fields.length != 5) return expression;
  final [minute, hour, day, month, weekday] = fields;
  final number = RegExp(r'^\d{1,2}$');
  final step = RegExp(r'^\*/(\d{1,2})$');
  String two(String value) => value.padLeft(2, '0');
  if (day == '*' && month == '*') {
    if (number.hasMatch(minute) && number.hasMatch(hour)) {
      final at = '${two(hour)}:${two(minute)} UTC';
      if (weekday == '*') return 'Every day at $at';
      if (number.hasMatch(weekday)) {
        final index = int.parse(weekday) % 7;
        return 'Every ${_weekdays[index]} at $at';
      }
    }
    if (hour == '*' && weekday == '*') {
      if (minute == '*') return 'Every minute';
      if (step.firstMatch(minute) case final match?) {
        return 'Every ${match.group(1)} minutes';
      }
      if (number.hasMatch(minute)) return 'Every hour at minute $minute';
    }
  }
  return 'Cron $expression UTC';
}
