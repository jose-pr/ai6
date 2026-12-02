import 'package:flutter_test/flutter_test.dart';
import 'package:outer_office/main.dart';

void main() {
  test(
    'the Station view reads a Theater probe and resources from the wire',
    () {
      final station = StationSummary.fromJson({
        'station_id': 'hq',
        'healthy': true,
        'headquarters': true,
        'seen': 20,
        'roles': ['execution'],
        'running': 0,
        'capacity': 2,
        'operations': ['G'],
        'resources': {'sampled_at': 19.0, 'memory_total_mb': 4096.0},
        'theaters': [
          {
            'id': 'lab',
            'access': 'ssh',
            'agents': 'auto',
            'egress': 'direct',
            'requires': {
              'tools': ['git>=2.0'],
              'disk_mb': 512.0,
            },
            'report': {
              'checked_at': 18,
              'found': {'git': 'git version 2.51'},
              'unmet': [
                {
                  'name': 'disk',
                  'requirement': '512 MiB free',
                  'reason': 'full',
                },
              ],
            },
            'resources': {'sampled_at': 18.0, 'memory_total_mb': 1024.0},
          },
        ],
      });
      final theater = station.theaters.single;
      expect(station.resources?.memoryTotalMb, 4096);
      expect(theater.resources?.memoryTotalMb, 1024);
      expect(theater.requires?.description, 'git>=2.0, 512 MiB free');
      expect(theater.report?.found, {'git': 'git version 2.51'});
      expect(theater.report?.unmet, ['512 MiB free: full']);
    },
  );

  test('a Station that reports a refused library reads as degraded', () {
    final station = StationSummary.fromJson({
      'station_id': 's-1',
      'healthy': true,
      'headquarters': false,
      'seen': 1.0,
      'roles': <String>['execution'],
      'running': 0,
      'capacity': 2,
      'operations': <String>[],
      'degraded': [
        {
          'kind': 'library',
          'subject': 'claude.dll',
          'reason': 'not loaded, refused: digest differs (ai6_agent_handler)',
          'depends': ['Agents without a loaded handler: 007'],
        },
      ],
    });
    expect(station.degraded, hasLength(1));
    expect(
      station.degraded.single.description,
      'library claude.dll: not loaded, refused: digest differs '
      '(ai6_agent_handler) (needed by Agents without a loaded handler: 007)',
    );
  });

  test('a Station that reports nothing is whole', () {
    final station = StationSummary.fromJson({
      'station_id': 's-1',
      'healthy': true,
      'headquarters': false,
      'seen': 1.0,
      'roles': <String>[],
      'running': 0,
      'capacity': 0,
      'operations': <String>[],
    });
    expect(station.degraded, isEmpty);
  });
}
