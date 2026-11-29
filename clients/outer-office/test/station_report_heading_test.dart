import 'package:flutter_test/flutter_test.dart';
import 'package:outer_office/main.dart';

void main() {
  test('a Station report is headed by the Chief of Station', () {
    final board = StationBoardSummary.fromJson({
      'headquarters_station': 'station-alpha',
      'stations': [
        {
          'station_id': 'station-alpha',
          'healthy': true,
          'headquarters': true,
          'seen': 1000,
          'roles': ['control'],
          'running': 0,
          'capacity': 1,
          'operations': <String>[],
          // The wire key keeps its name.
          'head_of_station': {
            'station': 'station-alpha',
            'at': 1000,
            'summary': 'Fine.',
            'findings': <Map<String, dynamic>>[],
            'agent': '007',
          },
        },
      ],
    });
    final report = board.stations.single.headOfStation!;
    expect(report.heading, startsWith('Chief of Station 007 · '));
    expect(report.heading, isNot(contains('Head of Station')));
  });
}
