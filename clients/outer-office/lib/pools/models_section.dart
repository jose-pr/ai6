import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../main.dart';

/// Which of the three answers a handler gave for one part of its start options.
enum OptionOutcome { known, unknown, notSupported }

/// What a handler said of one part a Run can start with: the values, why it could not tell, or
/// that it has no such thing. A missing report is never read as [OptionOutcome.notSupported].
@immutable
class StartAnswer<T> {
  const StartAnswer.known(T value)
    : this._(outcome: OptionOutcome.known, value: value);

  const StartAnswer.unknown(String reason)
    : this._(outcome: OptionOutcome.unknown, reason: reason);

  const StartAnswer.notSupported()
    : this._(outcome: OptionOutcome.notSupported);

  const StartAnswer._({required this.outcome, this.value, this.reason});

  final OptionOutcome outcome;
  final T? value;
  final String? reason;

  bool get isKnown => outcome == OptionOutcome.known;

  factory StartAnswer.fromJson(Object? raw, T Function(Object? value) decode) {
    if (raw is! Map<String, dynamic>) {
      return const StartAnswer.unknown('the handler did not say');
    }
    return switch (raw['state']) {
      'known' => StartAnswer.known(decode(raw['value'])),
      'not_supported' => const StartAnswer.notSupported(),
      'unknown' => StartAnswer.unknown(
        raw['reason'] as String? ?? 'the handler did not say',
      ),
      _ => const StartAnswer.unknown('the handler did not say'),
    };
  }

  /// Renders this answer: [known] when known, `Unknown: why` when unknown, or a note that the
  /// handler cannot be asked when not supported.
  String format(String Function(T value) known) => switch (outcome) {
    OptionOutcome.known => known(value as T),
    OptionOutcome.unknown => 'Unknown: ${reason ?? 'the handler did not say'}',
    OptionOutcome.notSupported => 'Not supported: this handler cannot be asked',
  };
}

/// One model a harness says an account may use.
@immutable
class DiscoveredModel {
  const DiscoveredModel({
    required this.id,
    this.name,
    this.description,
    this.efforts = const [],
  });

  /// What a roster names it (`model = "..."`).
  final String id;
  final String? name;
  final String? description;

  /// The efforts this model takes, by identifier; empty when the harness does not say per model.
  final List<String> efforts;

  String get label => efforts.isEmpty ? id : '$id (${efforts.join(', ')})';

  factory DiscoveredModel.fromJson(Map<String, dynamic> json) =>
      DiscoveredModel(
        id: json['id'] as String,
        name: json['name'] as String?,
        description: json['description'] as String?,
        efforts: [...?(json['efforts'] as List<dynamic>?)?.cast<String>()],
      );
}

/// One value a person may pick for an effort or a mode.
@immutable
class DiscoveredChoice {
  const DiscoveredChoice({required this.id, this.name, this.description});

  final String id;
  final String? name;
  final String? description;

  factory DiscoveredChoice.fromJson(Map<String, dynamic> json) =>
      DiscoveredChoice(
        id: json['id'] as String,
        name: json['name'] as String?,
        description: json['description'] as String?,
      );
}

/// One option a session starts with besides model, effort and mode.
@immutable
class DiscoveredConfigOption {
  const DiscoveredConfigOption({
    required this.id,
    required this.name,
    this.description,
    this.category,
    this.current,
    this.values = const [],
  });

  final String id;
  final String name;
  final String? description;
  final String? category;
  final String? current;
  final List<DiscoveredChoice> values;

  factory DiscoveredConfigOption.fromJson(Map<String, dynamic> json) =>
      DiscoveredConfigOption(
        id: json['id'] as String,
        name: json['name'] as String,
        description: json['description'] as String?,
        category: json['category'] as String?,
        current: json['current'] as String?,
        values: [
          for (final choice in json['values'] as List<dynamic>? ?? const [])
            DiscoveredChoice.fromJson(choice as Map<String, dynamic>),
        ],
      );
}

/// One session a harness holds, which a Run may resume.
@immutable
class DiscoveredSession {
  const DiscoveredSession({
    required this.id,
    this.title,
    this.directory,
    this.updatedAt,
  });

  final String id;
  final String? title;
  final String? directory;
  final String? updatedAt;

  factory DiscoveredSession.fromJson(Map<String, dynamic> json) =>
      DiscoveredSession(
        id: json['id'] as String,
        title: json['title'] as String?,
        directory: json['directory'] as String?,
        updatedAt: json['updated_at'] as String?,
      );
}

/// The sessions a harness lists, and whether the list stops short.
@immutable
class DiscoveredSessionList {
  const DiscoveredSessionList({this.sessions = const [], this.incomplete});

  final List<DiscoveredSession> sessions;
  final String? incomplete;

  factory DiscoveredSessionList.fromJson(Map<String, dynamic> json) =>
      DiscoveredSessionList(
        sessions: [
          for (final session in json['sessions'] as List<dynamic>? ?? const [])
            DiscoveredSession.fromJson(session as Map<String, dynamic>),
        ],
        incomplete: json['incomplete'] as String?,
      );
}

/// What a handler says of what a Run can start with: models, efforts, modes, other options and
/// sessions, each with its own [StartAnswer].
@immutable
class StartOptionsReport {
  const StartOptionsReport({
    required this.models,
    required this.efforts,
    required this.modes,
    required this.config,
    required this.sessions,
  });

  StartOptionsReport.unknown(String reason)
    : models = StartAnswer.unknown(reason),
      efforts = StartAnswer.unknown(reason),
      modes = StartAnswer.unknown(reason),
      config = StartAnswer.unknown(reason),
      sessions = StartAnswer.unknown(reason);

  final StartAnswer<List<DiscoveredModel>> models;
  final StartAnswer<List<DiscoveredChoice>> efforts;
  final StartAnswer<List<DiscoveredChoice>> modes;
  final StartAnswer<List<DiscoveredConfigOption>> config;
  final StartAnswer<DiscoveredSessionList> sessions;

  static List<DiscoveredChoice> _choices(Object? raw) => [
    for (final item in raw as List<dynamic>? ?? const [])
      DiscoveredChoice.fromJson(item as Map<String, dynamic>),
  ];

  factory StartOptionsReport.fromJson(Map<String, dynamic>? json) {
    return StartOptionsReport(
      models: StartAnswer.fromJson(
        json?['models'],
        (raw) => [
          for (final model in raw as List<dynamic>? ?? const [])
            DiscoveredModel.fromJson(model as Map<String, dynamic>),
        ],
      ),
      efforts: StartAnswer.fromJson(json?['efforts'], _choices),
      modes: StartAnswer.fromJson(json?['modes'], _choices),
      config: StartAnswer.fromJson(
        json?['config'],
        (raw) => [
          for (final option in raw as List<dynamic>? ?? const [])
            DiscoveredConfigOption.fromJson(option as Map<String, dynamic>),
        ],
      ),
      sessions: StartAnswer.fromJson(
        json?['sessions'],
        (raw) => DiscoveredSessionList.fromJson(
          raw as Map<String, dynamic>? ?? const {},
        ),
      ),
    );
  }
}

/// What one Station found of one account or route: what a Run on it can start with, as its handler
/// said.
@immutable
class DiscoveredModels {
  const DiscoveredModels({
    required this.station,
    required this.source,
    required this.handler,
    required this.options,
    this.tokenCap,
  });

  final String station;

  /// `pool/account`, or `agent/handler/model` for a route no pool serves.
  final String source;
  final String handler;
  final StartOptionsReport options;

  /// Tokens one request to a route may hold, when the route has a cap.
  final int? tokenCap;

  factory DiscoveredModels.fromJson(Map<String, dynamic> json) =>
      DiscoveredModels(
        station: json['station'] as String,
        source: json['source'] as String,
        handler: json['handler'] as String,
        tokenCap: (json['token_cap'] as num?)?.toInt(),
        options: StartOptionsReport.fromJson(
          json['options'] as Map<String, dynamic>?,
        ),
      );

  /// `opus, haiku`, `Unknown: why`, or `Not supported: this handler cannot be asked`.
  String get label => options.models.format(
    (models) => models.isEmpty
        ? 'Lists no model'
        : models.map((m) => m.label).join(', '),
  );

  String get effortsLabel => options.efforts.format(
    (efforts) => efforts.isEmpty ? 'None' : efforts.map((e) => e.id).join(', '),
  );

  String get modesLabel => options.modes.format(
    (modes) => modes.isEmpty ? 'None' : modes.map((m) => m.id).join(', '),
  );

  String get configLabel => options.config.format(
    (config) => config.isEmpty
        ? 'None'
        : config
              .map((c) => '${c.id} [${c.values.map((v) => v.id).join(', ')}]')
              .join(', '),
  );

  String get sessionsLabel => options.sessions.format((list) {
    final listed = list.sessions.isEmpty
        ? 'None'
        : list.sessions.map((s) => s.title ?? s.id).join(', ');
    return list.incomplete == null
        ? listed
        : '$listed (incomplete: ${list.incomplete})';
  });

  /// `Capped at 300000 tokens a request`, or empty for a route with no cap.
  String get capLabel =>
      tokenCap == null ? '' : 'Capped at $tokenCap tokens a request';
}

/// Shows the five parts of [entry.options] with their three outcomes (`known`, `unknown` with its
/// reason, or `not_supported` saying the handler cannot be asked).
class StartOptionsDetails extends StatelessWidget {
  const StartOptionsDetails({required this.entry, this.style, super.key});

  final DiscoveredModels entry;
  final TextStyle? style;

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (entry.tokenCap != null) Text(entry.capLabel, style: style),
        Text('Models: ${entry.label}', style: style),
        Text('Efforts: ${entry.effortsLabel}', style: style),
        Text('Modes: ${entry.modesLabel}', style: style),
        Text('Options: ${entry.configLabel}', style: style),
        Text('Sessions: ${entry.sessionsLabel}', style: style),
      ],
    );
  }
}

/// What each account and route can start with, as the Stations found it through their handlers.
/// It informs a person choosing a route's model, effort or mode; it makes no route.
class ModelsSection extends StatefulWidget {
  const ModelsSection({required this.board, super.key});

  final MissionBoard board;

  @override
  State<ModelsSection> createState() => _ModelsSectionState();
}

class _ModelsSectionState extends State<ModelsSection> {
  List<DiscoveredModels>? _found;
  String? _error;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  Future<void> _load() async {
    try {
      final found = await widget.board.loadModels();
      if (mounted) {
        setState(() {
          _found = found;
          _error = null;
        });
      }
    } on StateError catch (error) {
      if (mounted) setState(() => _error = error.message);
    }
  }

  @override
  Widget build(BuildContext context) {
    final found = _found;
    final theme = Theme.of(context);
    return Card(
      child: ExpansionTile(
        title: const Text('Models by account'),
        subtitle: Text(
          found == null
              ? (_error ?? 'Asking the Stations…')
              : 'What each account or route can start with, as its handler says. '
                    'Unknown means it could not say; not supported means the handler cannot be asked.',
        ),
        childrenPadding: const EdgeInsets.fromLTRB(16, 0, 16, 12),
        expandedCrossAxisAlignment: CrossAxisAlignment.start,
        children: [
          if (found != null && found.isEmpty)
            const Text('No Station has reported any yet.'),
          for (final entry in found ?? const <DiscoveredModels>[])
            Padding(
              padding: const EdgeInsets.only(top: 6),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    '${entry.source} · ${entry.handler} · ${entry.station}',
                    style: theme.textTheme.titleSmall,
                  ),
                  StartOptionsDetails(
                    entry: entry,
                    style: theme.textTheme.bodySmall,
                  ),
                ],
              ),
            ),
        ],
      ),
    );
  }
}
