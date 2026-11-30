import 'package:material_ui/material_ui.dart';

import '../theme/oo_tokens.dart';

enum SettingsClass { configured, riskStatus, fallback }

class SettingsNotice {
  const SettingsNotice(this.kind, this.text);

  final SettingsClass kind;
  final String text;

  static List<SettingsNotice> read(Object? value) => [
    if (value is List)
      for (final entry in value)
        if (entry case {'class': final String kind, 'text': final String text})
          if (kind == 'configured' ||
              kind == 'risk_status' ||
              kind == 'fallback')
            SettingsNotice(switch (kind) {
              'risk_status' => SettingsClass.riskStatus,
              'fallback' => SettingsClass.fallback,
              _ => SettingsClass.configured,
            }, text),
  ];

  factory SettingsNotice.legacyConfigured(String line) {
    const delimiter = ' is looser than the default ';
    final marker = line.indexOf(delimiter);
    if (marker < 0) return SettingsNotice(SettingsClass.configured, line);
    final settingAndValue = line.substring(0, marker);
    final split = settingAndValue.lastIndexOf(' ');
    if (split < 0) return SettingsNotice(SettingsClass.configured, line);
    final setting = settingAndValue.substring(0, split);
    final value = settingAndValue.substring(split + 1);
    final defaultValue = line.substring(marker + delimiter.length);
    return SettingsNotice(
      SettingsClass.configured,
      '$setting is set to $value (default $defaultValue)',
    );
  }

  factory SettingsNotice.legacyPeer(String line) {
    if (line.startsWith('station.peers.pin = true')) {
      return SettingsNotice(SettingsClass.riskStatus, line);
    }
    return SettingsNotice.legacyConfigured(line);
  }

  /// The last report of a Station running a version before classified status.
  factory SettingsNotice.legacyTheater(String line) {
    if (line.startsWith('ambient credential on the Theater:')) {
      return SettingsNotice(SettingsClass.fallback, line);
    }
    if (line.startsWith('trust_on_first_use:') ||
        line == 'host key check is off') {
      return SettingsNotice(SettingsClass.riskStatus, line);
    }
    return SettingsNotice(SettingsClass.configured, line);
  }
}

class SettingsNotices extends StatelessWidget {
  const SettingsNotices(this.notices, {super.key});

  final List<SettingsNotice> notices;

  @override
  Widget build(BuildContext context) {
    final configured = notices.where(
      (notice) => notice.kind == SettingsClass.configured,
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      spacing: 6,
      children: [
        if (configured.isNotEmpty) ...[
          Text(
            'Settings that differ from the default',
            style: Theme.of(context).textTheme.titleSmall,
          ),
          for (final notice in configured) Text(notice.text),
        ],
        for (final notice in notices)
          if (notice.kind == SettingsClass.riskStatus)
            RiskStatusBadge(notice.text)
          else if (notice.kind == SettingsClass.fallback)
            Text(
              'Warning: ${notice.text}',
              style: TextStyle(color: OoTokens.of(context).warning),
            ),
      ],
    );
  }
}

class RiskStatusBadge extends StatelessWidget {
  const RiskStatusBadge(this.text, {super.key});

  final String text;

  @override
  Widget build(BuildContext context) =>
      Chip(label: Text('Risk status: $text', softWrap: true));
}
