import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../main.dart';
import '../theme/oo_theme.dart';

/// Peer-pairing and enrollment desk for one Station (`station.enroll`).
class StationPairingPanel extends StatefulWidget {
  const StationPairingPanel({
    required this.board,
    required this.station,
    super.key,
  });

  final MissionBoard board;
  final StationSummary station;

  @override
  State<StationPairingPanel> createState() => _StationPairingPanelState();
}

class _StationPairingPanelState extends State<StationPairingPanel> {
  final _labelController = TextEditingController();
  final _usesController = TextEditingController(text: '1');
  final _validForController = TextEditingController(text: '1h');
  final _deviceCodeController = TextEditingController();
  final _submitPinController = TextEditingController();
  int? _submitSlot;

  bool _loading = true;
  bool _busy = false;
  String? _error;
  String? _notice;
  StationPairingStatus? _status;
  StationPairingInvitation? _invitation;
  StationPairingPin? _shownPin;
  StationPairingDevice? _device;
  Timer? _invitationTimer;
  Timer? _pinTimer;

  String get _stationId => widget.station.stationId;

  static Duration? _parsePairingDuration(String raw) {
    final trimmed = raw.trim();
    final match = RegExp(r'^(\d+)(s|m|h|d)?$').firstMatch(trimmed);
    if (match == null) return null;
    final count = int.tryParse(match.group(1)!);
    if (count == null || count <= 0) return null;
    final multiplier = switch (match.group(2)) {
      null || 's' => 1,
      'm' => 60,
      'h' => 3600,
      'd' => 86400,
      _ => 1,
    };
    return Duration(seconds: count * multiplier);
  }

  static Duration _delayUntil(
    double? expiresEpochSeconds, {
    Duration? fallback,
  }) {
    if (expiresEpochSeconds != null) {
      final millis =
          (expiresEpochSeconds * 1000).round() -
          DateTime.now().millisecondsSinceEpoch;
      return millis <= 0 ? Duration.zero : Duration(milliseconds: millis);
    }
    return fallback ?? const Duration(hours: 1);
  }

  void _cancelSecretTimers() {
    _invitationTimer?.cancel();
    _invitationTimer = null;
    _pinTimer?.cancel();
    _pinTimer = null;
  }

  void _scheduleInvitationExpiry(StationPairingInvitation invitation) {
    _invitationTimer?.cancel();
    final delay = _delayUntil(
      invitation.expires,
      fallback: _parsePairingDuration(invitation.validFor),
    );
    _invitationTimer = Timer(delay, () {
      if (!mounted) return;
      setState(() => _invitation = null);
    });
  }

  void _schedulePinExpiry(StationPairingPin pin) {
    _pinTimer?.cancel();
    final delay = _delayUntil(pin.expires);
    _pinTimer = Timer(delay, () {
      if (!mounted) return;
      setState(() => _shownPin = null);
    });
  }

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(StationPairingPanel oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.station.stationId != widget.station.stationId ||
        oldWidget.board != widget.board) {
      _cancelSecretTimers();
      _invitation = null;
      _shownPin = null;
      _device = null;
      _notice = null;
      _load();
    }
  }

  @override
  void dispose() {
    _cancelSecretTimers();
    _labelController.dispose();
    _usesController.dispose();
    _validForController.dispose();
    _deviceCodeController.dispose();
    _submitPinController.dispose();
    super.dispose();
  }

  Future<void> _load() async {
    _cancelSecretTimers();
    if (!widget.board.demo && !widget.board.canEnrollStation(_stationId)) {
      setState(() {
        _loading = false;
        _status = null;
        _invitation = null;
        _shownPin = null;
        _error = 'Requires station.enroll on station:$_stationId.';
      });
      return;
    }
    setState(() {
      _loading = true;
      _invitation = null;
      _shownPin = null;
      _error = null;
    });
    try {
      final status = await widget.board.loadStationPairing(_stationId);
      if (!mounted) return;
      setState(() {
        _loading = false;
        _status = status;
      });
    } catch (error) {
      if (!mounted) return;
      setState(() {
        _loading = false;
        _error = error.toString();
      });
    }
  }

  Future<void> _runAction(Future<void> Function() work) async {
    if (_busy) return;
    setState(() {
      _busy = true;
      _error = null;
      _notice = null;
    });
    try {
      await work();
    } catch (error) {
      if (!mounted) return;
      setState(() {
        _error = error.toString();
      });
    } finally {
      if (mounted) {
        setState(() {
          _busy = false;
        });
      }
    }
  }

  Future<void> _mintInvite() => _runAction(() async {
    final uses = int.tryParse(_usesController.text.trim()) ?? 0;
    if (uses < 1) {
      throw StateError('Uses must be at least 1.');
    }
    final validFor = _validForController.text.trim().isEmpty
        ? '1h'
        : _validForController.text.trim();
    final created = await widget.board.createPairingInvitation(
      _stationId,
      uses: uses,
      validFor: validFor,
      label: _labelController.text.trim(),
    );
    if (!mounted) return;
    setState(() {
      _invitation = created;
      _notice = 'Created invitation ${created.id}.';
    });
    _scheduleInvitationExpiry(created);
  });

  Future<void> _showPin() => _runAction(() async {
    final shown = await widget.board.showPairingPin(_stationId);
    final status = await widget.board.loadStationPairing(_stationId);
    if (!mounted) return;
    setState(() {
      _shownPin = shown;
      _status = status;
      _notice = 'Showing a fresh pairing PIN.';
    });
    _schedulePinExpiry(shown);
  });

  Future<void> _clearPin() => _runAction(() async {
    await widget.board.clearPairingPin(_stationId);
    final status = await widget.board.loadStationPairing(_stationId);
    if (!mounted) return;
    _pinTimer?.cancel();
    _pinTimer = null;
    setState(() {
      _shownPin = null;
      _status = status;
      _notice = 'Pairing PIN withdrawn.';
    });
  });

  Future<void> _submitPin() => _runAction(() async {
    final pin = _submitPinController.text.trim();
    if (pin.isEmpty) {
      throw StateError('Enter the PIN shown by the joining Station.');
    }
    await widget.board.submitPairingPin(_stationId, pin, slot: _submitSlot);
    final status = await widget.board.loadStationPairing(_stationId);
    if (!mounted) return;
    setState(() {
      _submitPinController.clear();
      _status = status;
      _notice = 'PIN submitted to the waiting slot.';
    });
  });

  Future<void> _inspectDevice() => _runAction(() async {
    final code = _deviceCodeController.text.trim();
    if (code.isEmpty) {
      throw StateError('Enter the device code shown by the joining Station.');
    }
    final device = await widget.board.inspectPairingDevice(_stationId, code);
    if (!mounted) return;
    setState(() {
      _device = device;
    });
  });

  Future<void> _decideDevice({required bool approve}) => _runAction(() async {
    final code = _deviceCodeController.text.trim();
    if (code.isEmpty) {
      throw StateError('Enter the device code first.');
    }
    final expectedPeerId = _device?.id;
    if (approve && (expectedPeerId == null || expectedPeerId.isEmpty)) {
      throw StateError(
        'Inspect the code to check the joiner ID before approving.',
      );
    }
    final decided = await widget.board.decidePairingDevice(
      _stationId,
      code,
      approve: approve,
      expectedPeerId: expectedPeerId,
    );
    if (!mounted) return;
    setState(() {
      _device = null;
      _deviceCodeController.clear();
      _notice = approve ? 'Approved ${decided.id}.' : 'Denied ${decided.id}.';
    });
  });

  @override
  Widget build(BuildContext context) {
    final tokens = OoTokens.of(context);
    final textTheme = Theme.of(context).textTheme;
    final status = _status;
    final weakened = [
      ...widget.station.peersWeakened,
      if (status != null)
        for (final line in status.peersWeakened)
          if (!widget.station.peersWeakened.contains(line)) line,
    ];

    return ListView(
      padding: const EdgeInsets.all(24),
      children: [
        Row(
          children: [
            Expanded(
              child: Text(
                'Peer enrollment and pairing',
                style: textTheme.titleMedium,
              ),
            ),
            OutlinedButton.icon(
              onPressed: _loading || _busy ? null : _load,
              icon: const Icon(Icons.refresh, size: 16),
              label: const Text('Refresh'),
            ),
          ],
        ),
        const SizedBox(height: 12),
        if (_loading) const LinearProgressIndicator(),
        if (_error != null)
          Card(
            color: tokens.danger.withValues(alpha: 0.12),
            child: Padding(
              padding: const EdgeInsets.all(12),
              child: Text(_error!, style: TextStyle(color: tokens.danger)),
            ),
          ),
        if (_notice != null)
          Card(
            color: tokens.success.withValues(alpha: 0.12),
            child: Padding(
              padding: const EdgeInsets.all(12),
              child: Text(_notice!),
            ),
          ),
        for (final line in weakened)
          Padding(
            padding: const EdgeInsets.only(top: 8),
            child: Card(
              color: tokens.warning.withValues(alpha: 0.14),
              child: Padding(
                padding: const EdgeInsets.all(12),
                child: Text(
                  'Weakened: $line',
                  style: TextStyle(color: tokens.warning),
                ),
              ),
            ),
          ),
        if (status != null) ...[
          const SizedBox(height: 12),
          Card(
            child: Padding(
              padding: const EdgeInsets.all(16),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    status.listening ? 'Listening on ${status.listen ?? '?'}' : 'Peer listener is not running (set [station.peers] listen).',
                    style: textTheme.titleSmall,
                  ),
                  if (status.peerId case final peerId?) ...[
                    const SizedBox(height: 4),
                    SelectableText('Peer ID: $peerId'),
                  ],
                  const SizedBox(height: 8),
                  Text(
                    'Modes: '
                    'invitation ${status.options.invitation ? 'on' : 'off'}, '
                    'device flow ${status.options.device ? 'on' : 'off'}, '
                    'PIN ${status.options.pin ? 'on' : 'off'}',
                  ),
                ],
              ),
            ),
          ),
          if (status.listening) ...[
            const SizedBox(height: 16),
            Card(
              child: Padding(
                padding: const EdgeInsets.all(16),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text('Invitation link', style: textTheme.titleSmall),
                    const SizedBox(height: 8),
                    Row(
                      children: [
                        SizedBox(
                          width: 90,
                          child: TextField(
                            controller: _usesController,
                            decoration: const InputDecoration(
                              labelText: 'Uses',
                              border: OutlineInputBorder(),
                            ),
                          ),
                        ),
                        const SizedBox(width: 8),
                        SizedBox(
                          width: 110,
                          child: TextField(
                            controller: _validForController,
                            decoration: const InputDecoration(
                              labelText: 'Valid for',
                              border: OutlineInputBorder(),
                            ),
                          ),
                        ),
                        const SizedBox(width: 8),
                        Expanded(
                          child: TextField(
                            controller: _labelController,
                            decoration: const InputDecoration(
                              labelText: 'Label (optional)',
                              border: OutlineInputBorder(),
                            ),
                          ),
                        ),
                        const SizedBox(width: 12),
                        FilledButton(
                          onPressed: _busy || !status.options.invitation
                              ? null
                              : _mintInvite,
                          child: const Text('Mint invitation link'),
                        ),
                      ],
                    ),
                    if (_invitation case final invitation?) ...[
                      const SizedBox(height: 12),
                      SelectableText(
                        invitation.link,
                        key: const ValueKey('pairing-invitation-link'),
                      ),
                    ],
                  ],
                ),
              ),
            ),
            const SizedBox(height: 16),
            Card(
              child: Padding(
                padding: const EdgeInsets.all(16),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text('Device-flow approval', style: textTheme.titleSmall),
                    const SizedBox(height: 8),
                    Row(
                      children: [
                        Expanded(
                          child: TextField(
                            key: const ValueKey('pairing-device-code-input'),
                            controller: _deviceCodeController,
                            readOnly: _busy,
                            onChanged: (_) => setState(() => _device = null),
                            decoration: const InputDecoration(
                              labelText: 'User code shown by joining Station',
                              border: OutlineInputBorder(),
                            ),
                          ),
                        ),
                        const SizedBox(width: 12),
                        FilledButton(
                          key: const ValueKey('pairing-inspect-device-button'),
                          onPressed: _busy || !status.options.device
                              ? null
                              : _inspectDevice,
                          child: const Text('Inspect code'),
                        ),
                      ],
                    ),
                    if (_device case final device?) ...[
                      const SizedBox(height: 12),
                      Container(
                        key: const ValueKey('pairing-device-details'),
                        padding: const EdgeInsets.all(12),
                        decoration: BoxDecoration(
                          border: Border.all(color: tokens.border),
                          borderRadius: BorderRadius.circular(8),
                        ),
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            SelectableText('Joiner ID: ${device.id}'),
                            Text(
                              'From: ${device.source ?? 'an address not shown'}',
                            ),
                            Text(
                              'Claimed label (unverified — the joiner\'s own word): ${device.label}',
                            ),
                            Text(
                              'Expires: ${DateTime.fromMillisecondsSinceEpoch((device.expires * 1000).round(), isUtc: true).toIso8601String()}',
                            ),
                            const SizedBox(height: 10),
                            Row(
                              children: [
                                FilledButton(
                                  key: const ValueKey(
                                    'pairing-approve-device-button',
                                  ),
                                  onPressed: _busy
                                      ? null
                                      : () => _decideDevice(approve: true),
                                  child: const Text('Approve'),
                                ),
                                const SizedBox(width: 8),
                                OutlinedButton(
                                  key: const ValueKey(
                                    'pairing-deny-device-button',
                                  ),
                                  onPressed: _busy
                                      ? null
                                      : () => _decideDevice(approve: false),
                                  child: const Text('Deny'),
                                ),
                              ],
                            ),
                          ],
                        ),
                      ),
                    ],
                  ],
                ),
              ),
            ),
            const SizedBox(height: 16),
            Card(
              child: Padding(
                padding: const EdgeInsets.all(16),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text('PIN pairing', style: textTheme.titleSmall),
                    const SizedBox(height: 8),
                    Row(
                      children: [
                        FilledButton(
                          onPressed: _busy || !status.options.pin
                              ? null
                              : _showPin,
                          child: const Text('Show PIN'),
                        ),
                        const SizedBox(width: 8),
                        OutlinedButton(
                          onPressed: _busy ? null : _clearPin,
                          child: const Text('Withdraw PIN'),
                        ),
                      ],
                    ),
                    if (_shownPin case final shown?) ...[
                      const SizedBox(height: 8),
                      SelectableText(
                        'PIN: ${shown.pin} (${shown.pinAttempts} attempts)',
                      ),
                    ] else if (status.pinExpires != null) ...[
                      const SizedBox(height: 8),
                      const Text('A pairing PIN is currently active.'),
                    ],
                    if (status.slots.isNotEmpty || status.options.pin) ...[
                      const SizedBox(height: 12),
                      for (final slot in status.slots)
                        ListTile(
                          dense: true,
                          contentPadding: EdgeInsets.zero,
                          title: Text('Slot ${slot.slot}: ${slot.id}'),
                          subtitle: Text(slot.source ?? 'an address not shown'),
                          trailing: TextButton(
                            onPressed: () =>
                                setState(() => _submitSlot = slot.slot),
                            child: Text(
                              _submitSlot == slot.slot
                                  ? 'Selected'
                                  : 'Use slot',
                            ),
                          ),
                        ),
                      Row(
                        children: [
                          Expanded(
                            child: TextField(
                              controller: _submitPinController,
                              decoration: InputDecoration(
                                labelText: _submitSlot == null
                                    ? 'Submit PIN from joiner'
                                    : 'Submit PIN for slot $_submitSlot',
                                border: const OutlineInputBorder(),
                              ),
                            ),
                          ),
                          const SizedBox(width: 12),
                          FilledButton(
                            onPressed: _busy || !status.options.pin
                                ? null
                                : _submitPin,
                            child: const Text('Submit PIN'),
                          ),
                        ],
                      ),
                    ],
                  ],
                ),
              ),
            ),
          ],
        ],
      ],
    );
  }
}
