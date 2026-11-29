import 'package:flutter_test/flutter_test.dart';
import 'package:outer_office/pools/models_section.dart';

void main() {
  test('a route with a token cap says so and one without says nothing', () {
    final options = {
      'models': {'state': 'known', 'value': <dynamic>[]},
      'efforts': {'state': 'not_supported'},
      'modes': {'state': 'not_supported'},
      'config': {'state': 'not_supported'},
      'sessions': {'state': 'not_supported'},
    };
    final capped = DiscoveredModels.fromJson({
      'station': 's',
      'source': '007/claude/a',
      'handler': 'claude',
      'token_cap': 300000,
      'options': options,
    });
    final open = DiscoveredModels.fromJson({
      'station': 's',
      'source': '007/claude/b',
      'handler': 'claude',
      'options': options,
    });
    expect(capped.capLabel, 'Capped at 300000 tokens a request');
    expect(open.tokenCap, isNull);
    expect(open.capLabel, isEmpty);
  });

  test('a missing report is unknown and never inferred as not supported', () {
    final missing = DiscoveredModels.fromJson({
      'station': 's',
      'source': '007/acp/-',
      'handler': 'acp',
    });
    expect(missing.options.models.outcome, OptionOutcome.unknown);
    expect(missing.options.efforts.outcome, OptionOutcome.unknown);
    expect(missing.options.modes.outcome, OptionOutcome.unknown);
    expect(missing.options.config.outcome, OptionOutcome.unknown);
    expect(missing.options.sessions.outcome, OptionOutcome.unknown);
    expect(missing.label, 'Unknown: the handler did not say');
  });
}
