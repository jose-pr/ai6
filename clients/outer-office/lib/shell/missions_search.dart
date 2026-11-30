import 'package:material_ui/material_ui.dart';

import '../main.dart';
import '../routes/oo_route.dart';
import 'oo_shell.dart' show OoPage;

/// Search the Registry, including Missions outside the board's window.
class MissionsSearch extends StatefulWidget {
  const MissionsSearch({
    required this.board,
    required this.route,
    required this.onRoute,
    super.key,
  });

  final MissionBoard board;
  final OoRoute route;
  final ValueChanged<OoRoute> onRoute;

  @override
  State<MissionsSearch> createState() => _MissionsSearchState();
}

class _MissionsSearchState extends State<MissionsSearch> {
  late final _operation = TextEditingController(
    text: widget.route['operation_id'],
  );
  late final _agent = TextEditingController(text: widget.route['agent']);
  final _text = TextEditingController();
  final _handle = TextEditingController();
  final _ticket = TextEditingController();
  String _state = '';
  Future<({List<Map<String, dynamic>> missions, bool more})>? _request;

  void _search() {
    final filters = {
      'operation': _operation.text.trim(),
      'agent': _agent.text.trim(),
      'state': _state,
      'handle': _handle.text.trim(),
      'ticket': _ticket.text.trim(),
      'text': _text.text.trim(),
    }..removeWhere((_, value) => value.isEmpty);
    final request = widget.board.searchMissions(filters);
    setState(() {
      _request = request;
    });
  }

  @override
  void dispose() {
    for (final controller in [_operation, _agent, _text, _handle, _ticket]) {
      controller.dispose();
    }
    super.dispose();
  }

  Widget _field(String label, TextEditingController controller) => SizedBox(
    width: 170,
    child: TextField(
      controller: controller,
      decoration: InputDecoration(labelText: label),
      onSubmitted: (_) => _search(),
    ),
  );

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.symmetric(horizontal: 24),
    child: ExpansionTile(
      title: const Text('Search the Registry'),
      children: [
        Wrap(
          spacing: 12,
          runSpacing: 8,
          crossAxisAlignment: WrapCrossAlignment.center,
          children: [
            _field('Words', _text),
            _field('Handle', _handle),
            _field('Ticket key', _ticket),
            _field('Operation', _operation),
            _field('Agent', _agent),
            SizedBox(
              width: 170,
              child: DropdownButtonFormField<String>(
                initialValue: _state,
                isExpanded: true,
                decoration: const InputDecoration(labelText: 'State'),
                items: const [
                  DropdownMenuItem(value: '', child: Text('Any state')),
                  DropdownMenuItem(value: 'new', child: Text('Queued')),
                  DropdownMenuItem(value: 'held', child: Text('Held')),
                  DropdownMenuItem(value: 'claimed', child: Text('Claimed')),
                  DropdownMenuItem(value: 'done', child: Text('Done')),
                  DropdownMenuItem(value: 'failed', child: Text('Failed')),
                ],
                onChanged: (value) => setState(() => _state = value ?? ''),
              ),
            ),
            FilledButton(onPressed: _search, child: const Text('Search')),
          ],
        ),
        if (_request case final request?)
          FutureBuilder(
            future: request,
            builder: (context, read) {
              if (read.connectionState != ConnectionState.done) {
                return const LinearProgressIndicator();
              }
              if (read.data case final page?) {
                if (page.missions.isEmpty) {
                  return const Text('No Missions matched.');
                }
                return Column(
                  children: [
                    for (final mission in page.missions)
                      ListTile(
                        title: Text(
                          '${mission['handle']} · ${mission['title']}',
                        ),
                        subtitle: Text(
                          '${mission['operation_id']} · ${mission['state']}',
                        ),
                        onTap: () => widget.onRoute(
                          const OoRoute(OoPage.missions)
                              .withField(
                                'operation_id',
                                mission['operation_id'] as String,
                              )
                              .withField(
                                'mission_id',
                                mission['mission_id'] as String,
                              ),
                        ),
                      ),
                    if (page.more)
                      const Text('More Missions matched. Refine your search.'),
                  ],
                );
              }
              return const Text('Mission search failed. Try again.');
            },
          ),
      ],
    ),
  );
}
