/// What the hosts say they have loaded: each provider with the schema and form of its own
/// configuration, as the gateway merges them (`GET /v1/user/providers`).
library;

import 'package:flutter/foundation.dart';

/// One kind of account an account provider offers, as a Station reports it.
@immutable
class ReportedAccountKind {
  const ReportedAccountKind({
    required this.id,
    required this.title,
    this.description = '',
    this.settings,
    this.form,
    this.provides = const [],
    this.notices = const [],
  });

  final String id;
  final String title;
  final String description;

  /// The schema of the kind's settings; a property marked `x-sensitive` is a credential. Absent
  /// when the host left it out.
  final Map<String, Object?>? settings;
  final Map<String, Object?>? form;

  /// The standards an account of the kind provides.
  final List<String> provides;

  /// What using the kind weakens.
  final List<String> notices;

  factory ReportedAccountKind.fromJson(
    Map<String, dynamic> json,
  ) => ReportedAccountKind(
    id: json['id'] as String,
    title: json['title'] as String? ?? json['id'] as String,
    description: json['description'] as String? ?? '',
    settings: (json['settings'] as Map<String, dynamic>?)
        ?.cast<String, Object?>(),
    form: (json['form'] as Map<String, dynamic>?)?.cast<String, Object?>(),
    provides: ((json['provides'] as List<dynamic>?) ?? const []).cast<String>(),
    notices: ((json['notices'] as List<dynamic>?) ?? const []).cast<String>(),
  );
}

/// One provider, the hosts that have it, and what draws its settings.
@immutable
class ReportedProvider {
  const ReportedProvider({
    required this.id,
    required this.name,
    required this.kinds,
    required this.hosts,
    this.schema,
    this.form,
    this.unavailable,
    this.schemaOmitted = false,
    this.accountKinds = const [],
  });

  final String id;
  final String name;

  /// The kinds of account it offers, when it is an account provider.
  final List<ReportedAccountKind> accountKinds;

  /// The Guatiao kinds it serves, such as `ai6_safehouse`.
  final List<String> kinds;

  /// The Stations (and `gateway`) that have it loaded.
  final List<String> hosts;

  /// The JSON Schema of its configuration and Guatiao's form over it; absent when it takes none.
  final Map<String, Object?>? schema;
  final Map<String, Object?>? form;

  /// Why it cannot run on the host that reported it, when it said.
  final String? unavailable;

  /// The host left the schema out to keep its report small.
  final bool schemaOmitted;

  /// Whether the provider takes settings at all.
  bool get hasSettings => schema != null;

  factory ReportedProvider.fromJson(
    Map<String, dynamic> json,
  ) => ReportedProvider(
    id: json['id'] as String,
    name: json['name'] as String? ?? json['id'] as String,
    kinds: ((json['kinds'] as List<dynamic>?) ?? const []).cast<String>(),
    hosts: ((json['hosts'] as List<dynamic>?) ?? const []).cast<String>(),
    schema: (json['schema'] as Map<String, dynamic>?)?.cast<String, Object?>(),
    form: (json['form'] as Map<String, dynamic>?)?.cast<String, Object?>(),
    unavailable: json['unavailable'] as String?,
    schemaOmitted: json['schema_omitted'] as bool? ?? false,
    accountKinds: [
      for (final kind in (json['account_kinds'] as List<dynamic>?) ?? const [])
        ReportedAccountKind.fromJson(kind as Map<String, dynamic>),
    ],
  );
}

/// Every provider the hosts report.
@immutable
class ProvidersReport {
  const ProvidersReport({
    this.providers = const [],
    this.hosts = const [],
    this.differs = const [],
  });

  final List<ReportedProvider> providers;

  /// The hosts that reported.
  final List<String> hosts;

  /// Providers whose schema is not the same on every host that has them.
  final List<String> differs;

  /// The providers serving the Guatiao kind [kind], by ID.
  List<ReportedProvider> serving(String kind) => [
    for (final provider in providers)
      if (provider.kinds.contains(kind)) provider,
  ]..sort((a, b) => a.id.compareTo(b.id));

  /// The provider [id] of [kind], when a host reports it.
  ReportedProvider? find(String kind, String id) {
    for (final provider in serving(kind)) {
      if (provider.id == id) return provider;
    }
    return null;
  }

  /// The kind [kind] of the account provider [provider], or, with none named, of the first account
  /// provider (by ID) that offers it.
  ReportedAccountKind? accountKind(String? provider, String kind) {
    for (final found in serving('account_provider')) {
      if (provider != null && provider.isNotEmpty && found.id != provider) {
        continue;
      }
      for (final offered in found.accountKinds) {
        if (offered.id == kind) return offered;
      }
    }
    return null;
  }

  /// Every kind the account providers offer, by ID, each once.
  List<String> get accountKindIds => {
    for (final found in serving('account_provider'))
      for (final kind in found.accountKinds) kind.id,
  }.toList()..sort();

  factory ProvidersReport.fromJson(
    Map<String, dynamic> json,
  ) => ProvidersReport(
    providers: [
      for (final provider in (json['providers'] as List<dynamic>? ?? const []))
        ReportedProvider.fromJson(provider as Map<String, dynamic>),
    ],
    hosts: ((json['hosts'] as List<dynamic>?) ?? const []).cast<String>(),
    differs: ((json['differs'] as List<dynamic>?) ?? const []).cast<String>(),
  );
}
