import 'dart:convert';

import 'package:material_ui/material_ui.dart';

import 'qm_record_list.dart';
import 'quartermaster_api.dart';

/// The MCP servers loadouts issue: each one's command, which loadouts issue it, and, on
/// request, the tools it lists. The server's own words are shown as plain text, never as
/// Markdown.
class McpServersPage extends StatefulWidget {
  const McpServersPage({
    required this.api,
    this.focus,
    this.onFocus,
    super.key,
  });

  final QuartermasterApi api;
  final String? focus;
  final ValueChanged<String?>? onFocus;

  @override
  State<McpServersPage> createState() => _McpServersPageState();
}

class _McpServersPageState extends State<McpServersPage> {
  final _listed = <String, Object>{};
  final _asking = <String>{};

  Future<void> _list(String name) async {
    setState(() {
      _asking.add(name);
      _listed.remove(name);
    });
    Object answer;
    try {
      answer = await widget.api.listTools(name);
    } on QmRefused catch (refused) {
      answer = refused.message;
    } on Object catch (error) {
      answer = '$error';
    }
    if (!mounted) return;
    setState(() {
      _asking.remove(name);
      _listed[name] = answer;
    });
  }

  @override
  Widget build(BuildContext context) => QmRecordList<List<QmRecord>>(
    api: widget.api,
    kind: 'mcps',
    noun: 'MCP server',
    plural: 'MCP Servers',
    focus: widget.focus,
    onFocus: widget.onFocus,
    loadExtra: (api) => api.canRead('loadouts')
        ? api.records('loadouts')
        : Future.value(const <QmRecord>[]),
    actions: (context, record) => [
      TextButton.icon(
        onPressed: _asking.contains(record.key)
            ? null
            : () => _list(record.key),
        icon: const Icon(Icons.build_outlined),
        label: const Text('List tools'),
      ),
    ],
    details: (context, record, loadouts) {
      final issuedBy = [
        for (final loadout in loadouts ?? const <QmRecord>[])
          if (loadout.list('mcp').contains(record.key)) loadout.key,
      ];
      final listed = _listed[record.key];
      return Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        spacing: 4,
        children: [
          const QmLine('Transport', 'stdio (a command the Station starts)'),
          QmLine('Command', record.list('command').join(' ')),
          QmLine('Denied tools', qmNames(record.list('deny'))),
          QmLine(
            'Issued by loadouts',
            loadouts == null ? 'unknown' : qmNames(issuedBy),
          ),
          if (_asking.contains(record.key))
            const Text('Asking a Station to start it and list its tools…'),
          switch (listed) {
            final String why => Text('Could not list: $why'),
            final McpTools tools => _Tools(tools),
            _ => const SizedBox.shrink(),
          },
        ],
      );
    },
  );
}

class _Tools extends StatelessWidget {
  const _Tools(this.tools);

  final McpTools tools;

  @override
  Widget build(BuildContext context) {
    if (tools.error case final error?) {
      return Text('Could not list: $error');
    }
    final who = [?tools.serverName, ?tools.serverVersion].join(' ');
    final count = tools.tools.length;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      spacing: 4,
      children: [
        Text(
          '$count ${count == 1 ? 'tool' : 'tools'}'
          '${who.isEmpty ? '' : ' from $who'}'
          '${tools.station == null ? '' : ', listed on ${tools.station}'}',
          style: Theme.of(context).textTheme.labelLarge,
        ),
        for (final tool in tools.tools)
          Padding(
            padding: const EdgeInsets.only(left: 8),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                SelectableText(
                  tool.name,
                  style: const TextStyle(fontWeight: FontWeight.w600),
                ),
                if (tool.description case final text?) SelectableText(text),
                if (tool.inputSchema != null)
                  SelectableText(
                    const JsonEncoder.withIndent('  ')
                        .convert(tool.inputSchema),
                    style: const TextStyle(fontFamily: 'monospace'),
                  ),
              ],
            ),
          ),
      ],
    );
  }
}
