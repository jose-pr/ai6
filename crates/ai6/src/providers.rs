//! The providers a host reports: what each serves and the schema and form of its configuration.

use guatiao::schema::validate::validate_value;
use guatiao::schema::{FieldRef, KindRef, SchemaDoc, SchemaRef};
use guatiao::{Alloc, Map, TryAsRef, Value};
use guatiao_serde::SerdeValue;
use serde::{Deserialize, Serialize};

use crate::provider_settings::ChosenSettings;

/// One loaded provider as a Station reports it: what it serves, and the schema and form of its
/// configuration, so a person can configure it without the app knowing its kind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderEntry {
    /// The provider ID.
    pub id: String,
    /// A human-readable provider name.
    pub name: String,
    /// The provider's version.
    pub version: String,
    /// Every Guatiao kind it serves, such as `ai6_agent_handler`.
    pub kinds: Vec<String>,
    /// The `sha256:HEX` digest of the library it came from, when the scan read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<String>,
    /// Why the provider is unavailable on this host, if it said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
    /// The JSON Schema of its configuration, as guatiao's value; absent when it takes none, or when
    /// the catalog was too large to carry it (`schema_omitted`). [`SchemaRef`] reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<SerdeValue>,
    /// Guatiao's form over that schema: the one it declares, else the one the schema implies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<SerdeValue>,
    /// Whether the schema and form were left out to keep the catalog within its budget.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub schema_omitted: bool,
    /// `sha256:HEX` of this entry's schema and form, to tell a changed provider without reading
    /// them.
    pub digest: String,
}

/// A provider library a Station found on its plugin paths and did not load, because its pin set
/// does not accept it. Everything here was read as data: nothing in the library ran.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoundLibrary {
    /// The file name a `plugin` record is keyed by.
    pub file: String,
    /// The `sha256:HEX` digest of its bytes.
    pub digest: String,
    /// The Guatiao kinds it declares, such as `ai6_agent_handler`. The provider IDs inside are
    /// known only once it loads, so they are not here unless the library declares them.
    pub kinds: Vec<String>,
    /// Every other `key=value` the library declares about itself.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub declared: Vec<String>,
    /// What the pin set said: `unpinned`, or `refused: <why>` when a record names the file and
    /// does not accept these bytes.
    pub verdict: String,
    /// Whether a `FILE.sig` sits beside it.
    #[serde(default)]
    pub signed: bool,
    /// The `ed25519:HEX` key, among those this Station's records name, whose signature that is.
    /// A signature does not say who made it, so a key no record names is not recognised.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
}

impl ProviderEntry {
    /// The entry without its schema and form.
    #[must_use]
    pub fn without_schema(mut self) -> Self {
        self.schema_omitted = self.schema.is_some() || self.form.is_some() || self.schema_omitted;
        self.schema = None;
        self.form = None;
        self
    }

    /// Whether it serves the Guatiao kind `kind`.
    #[must_use]
    pub fn serves(&self, kind: &str) -> bool {
        self.kinds.iter().any(|served| served == kind)
    }

    /// The configuration schema, when the entry carries one.
    #[must_use]
    pub fn schema_ref(&self) -> Option<SchemaRef<'_>> {
        SchemaRef::new(self.schema.as_ref()?)
    }
}

/// The prefix of a field's `format` that makes it a choice of the loaded providers of one
/// Guatiao kind: `provider:ai6_safehouse`.
pub const PROVIDER_FORMAT: &str = "provider:";

/// The prefix of the `format` of a field holding the settings of the provider a sibling field
/// chose: `settings-of:provider`. A `#section` after the name limits the settings to the fields of
/// the provider's schema marked with that `x-section`, as an Agent's handler settings are
/// (`settings-of:handler#agent`).
pub const SETTINGS_FORMAT: &str = "settings-of:";

/// The prefix of the `format` of a field standing for the settings written beside the provider's
/// name in the same object, as a secret provider's are: `flat-settings-of:provider`.
pub const FLAT_SETTINGS_FORMAT: &str = "flat-settings-of:";

/// The sibling field and the section a `settings-of:` format names.
#[must_use]
pub fn settings_of(format: &str) -> Option<(&str, Option<&str>)> {
    let rest = format.strip_prefix(SETTINGS_FORMAT)?;
    Some(match rest.split_once('#') {
        Some((field, section)) => (field, Some(section)),
        None => (rest, None),
    })
}

/// What the hosts report: each host with its providers.
pub type Reports = [(String, Vec<ProviderEntry>)];

/// Refuses a record whose provider settings are not the settings of the provider it chose,
/// against what the hosts report.
///
/// `schema` is the record's schema and `definition` the record, which is written as a guatiao
/// value to be read against it. For every field of `schema` whose format is `settings-of:<sibling>`,
/// the sibling's `provider:<kind>` format names the kind and the sibling's value the provider. A
/// provider that no host reports is judged by nobody (the hosts may be down) unless some host
/// reports other providers of that kind, in which case it is refused as not installed. Settings are
/// refused when the chosen provider's schema does not declare a key (or, with a section, does not
/// mark it for that section), naming the provider and the key, and when the value of a declared key
/// is not what the provider's schema accepts.
///
/// # Errors
///
/// A message naming the field, the provider and the key.
pub fn check_provider_settings<D: Serialize + ?Sized>(
    schema: &Value,
    definition: &D,
    reports: &Reports,
) -> Result<(), String> {
    let held = guatiao_serde::adapt::to_value_in(definition, Alloc::rust())
        .map_err(|error| error.to_string())?;
    let Some(field) = FieldRef::new("", schema) else {
        return Ok(());
    };
    walk(field.kind(), &held, reports, "")
}

/// The object a kind describes: itself, or the first object among a choice's arms.
fn object_of(kind: KindRef<'_>) -> Option<SchemaRef<'_>> {
    match kind {
        KindRef::Map(object) => SchemaRef::new(object),
        KindRef::Union(_) => kind.alternatives().find_map(object_of),
        _ => None,
    }
}

/// The kind of the values of a map whose keys are data: itself, or the first such among a choice's
/// arms.
fn values_of(kind: KindRef<'_>) -> Option<KindRef<'_>> {
    match kind {
        KindRef::MapOf(_) => Some(kind.values()),
        KindRef::Union(_) => kind.alternatives().find_map(values_of),
        _ => None,
    }
}

/// The `format` a field's own schema declares, whatever its kind.
fn format_of(field: &FieldRef<'_>) -> Option<String> {
    let schema = SchemaDoc::from_ref(SchemaRef::new(field.as_value())?).ok()?;
    schema
        .extra("format")
        .and_then(|format| <&str>::try_from(format).ok())
        .map(str::to_owned)
}

/// The Guatiao kind of the providers the field `sibling` of an object chooses.
fn provider_kind(fields: &[FieldRef<'_>], sibling: &str) -> Option<String> {
    let field = fields.iter().find(|field| field.key() == sibling)?;
    let format = format_of(field)?;
    format.strip_prefix(PROVIDER_FORMAT).map(str::to_owned)
}

fn text_of<'a>(map: &'a Map, key: &str) -> Option<&'a str> {
    map.get(key).and_then(|value| <&str>::try_from(value).ok())
}

fn joined(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_owned()
    } else {
        format!("{path}.{key}")
    }
}

fn walk(kind: KindRef<'_>, value: &Value, reports: &Reports, path: &str) -> Result<(), String> {
    if let Some(map) = TryAsRef::<Map>::try_as_ref(value) {
        let fields: Vec<FieldRef<'_>> = object_of(kind)
            .map(|object| object.fields().collect())
            .unwrap_or_default();
        // Settings written beside the provider's name are the keys the record does not
        // declare itself.
        for field in &fields {
            let Some(sibling) = format_of(field)
                .and_then(|format| format.strip_prefix(FLAT_SETTINGS_FORMAT).map(str::to_owned))
            else {
                continue;
            };
            let provider = provider_kind(&fields, &sibling);
            let chosen = text_of(map, &sibling);
            let mut beside = Map::new();
            for entry in map {
                if !fields.iter().any(|field| field.key() == entry.key()) {
                    beside.set(entry.key(), entry.value().clone());
                }
            }
            if let (Some(provider), Some(chosen)) = (provider, chosen) {
                let settings = ChosenSettings::from_value(&beside.into())
                    .map_err(|error| error.to_string())?;
                let here = joined(path, field.key());
                check_settings(&here, &provider, chosen, None, &settings, reports)?;
            }
        }
        let open = values_of(kind);
        for entry in map {
            let key = entry.key();
            let held = entry.value();
            let here = joined(path, key);
            let declared = fields.iter().find(|field| field.key() == key);
            let (member, format) = match (declared, open) {
                (Some(field), _) => (field.kind(), format_of(field)),
                (None, Some(values)) => {
                    let format = match values {
                        KindRef::Str { format, .. } => format.map(str::to_owned),
                        _ => None,
                    };
                    (values, format)
                }
                (None, None) => continue,
            };
            let format = format.unwrap_or_default();
            if let Some((sibling, section)) = settings_of(&format) {
                if TryAsRef::<Map>::try_as_ref(held).is_some() {
                    let provider = provider_kind(&fields, sibling);
                    let chosen = text_of(map, sibling);
                    if let (Some(provider), Some(chosen)) = (provider, chosen) {
                        let settings =
                            ChosenSettings::from_value(held).map_err(|error| error.to_string())?;
                        check_settings(&here, &provider, chosen, section, &settings, reports)?;
                    }
                }
                continue;
            }
            if let (Some(kind), Some(chosen)) = (
                format.strip_prefix(PROVIDER_FORMAT),
                <&str>::try_from(held)
                    .ok()
                    .filter(|chosen| !chosen.is_empty()),
            ) {
                check_installed(&here, kind, chosen, reports)?;
                continue;
            }
            walk(member, held, reports, &here)?;
        }
        return Ok(());
    }
    if let Ok(items) = <&[Value]>::try_from(value) {
        let inner = kind.items();
        for (index, item) in items.iter().enumerate() {
            walk(inner, item, reports, &format!("{path}[{index}]"))?;
        }
    }
    Ok(())
}

fn serving<'a>(kind: &'a str, reports: &'a Reports) -> impl Iterator<Item = &'a ProviderEntry> {
    reports
        .iter()
        .flat_map(|(_, entries)| entries)
        .filter(move |entry| entry.serves(kind))
}

fn check_installed(path: &str, kind: &str, chosen: &str, reports: &Reports) -> Result<(), String> {
    let any = serving(kind, reports).next().is_some();
    if any && !serving(kind, reports).any(|entry| entry.id == chosen) {
        let mut known: Vec<&str> = serving(kind, reports)
            .map(|entry| entry.id.as_str())
            .collect();
        known.sort_unstable();
        known.dedup();
        return Err(format!(
            "{path}: no host reports a provider {chosen:?} of kind {kind} (they report {})",
            known.join(", ")
        ));
    }
    Ok(())
}

fn check_settings(
    path: &str,
    kind: &str,
    chosen: &str,
    section: Option<&str>,
    settings: &ChosenSettings,
    reports: &Reports,
) -> Result<(), String> {
    check_installed(path, kind, chosen, reports)?;
    if settings.is_empty() {
        return Ok(());
    }
    let Some(entry) = serving(kind, reports)
        .find(|entry| entry.id == chosen && !(entry.schema.is_none() && entry.schema_omitted))
    else {
        return Ok(());
    };
    let schema = entry.schema_ref();
    let allowed: Vec<FieldRef<'_>> = schema
        .as_ref()
        .map(|schema| schema.fields().collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .filter(|field| {
            section.is_none_or(|section| {
                field
                    .extra("x-section")
                    .and_then(|held| <&str>::try_from(held).ok())
                    == Some(section)
            })
        })
        .collect();
    for (key, held) in settings.iter() {
        let Some(field) = allowed.iter().find(|field| field.key() == key) else {
            let names: Vec<&str> = allowed.iter().map(FieldRef::key).collect();
            let has = if names.is_empty() {
                "it takes none".to_owned()
            } else {
                format!("it takes {}", names.join(", "))
            };
            return Err(format!(
                "{path}: provider {chosen:?} has no setting {key:?} ({has})"
            ));
        };
        validate_value(*field, held)
            .map_err(|error| format!("{path}: provider {chosen:?} setting {key:?}: {error}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn guatiao_value(json: serde_json::Value) -> Value {
        guatiao_serde::from_serde(json).unwrap()
    }

    fn entry(id: &str, kind: &str, schema: Option<serde_json::Value>) -> ProviderEntry {
        ProviderEntry {
            id: id.to_owned(),
            name: id.to_owned(),
            version: "0".to_owned(),
            kinds: vec![kind.to_owned()],
            library: None,
            unavailable: None,
            schema: schema.map(|schema| SerdeValue::from(guatiao_value(schema))),
            form: None,
            schema_omitted: false,
            digest: String::new(),
        }
    }

    fn record_schema() -> Value {
        guatiao_value(json!({"type": "object", "properties": {
            "workspace": {"type": "object", "properties": {
                "provider": {"type": ["string", "null"], "format": "provider:ai6_safehouse"},
                "settings": {"type": "object", "format": "settings-of:provider"}
            }},
            "handler": {"type": ["string", "null"], "format": "provider:ai6_agent_handler"},
            "handler_settings": {"type": "object", "format": "settings-of:handler#agent"},
            "loose": {"type": "object", "format": "flat-settings-of:handler"}
        }}))
    }

    fn reports() -> Vec<(String, Vec<ProviderEntry>)> {
        vec![(
            "worker".to_owned(),
            vec![
                entry(
                    "git",
                    "ai6_safehouse",
                    Some(json!({"properties": {"base": {}, "branch": {}}})),
                ),
                entry("copy", "ai6_safehouse", None),
                entry(
                    "claude",
                    "ai6_agent_handler",
                    Some(json!({"properties": {
                        "allowed_tools": {"x-section": "agent"},
                        "program": {"x-section": "station"}
                    }})),
                ),
            ],
        )]
    }

    #[test]
    fn settings_are_the_chosen_providers_own() {
        let schema = record_schema();
        let reports = reports();
        let check =
            |definition: serde_json::Value| check_provider_settings(&schema, &definition, &reports);
        assert_eq!(
            check(json!({"workspace": {"provider": "git", "settings": {"base": "main"}}})),
            Ok(())
        );
        let refused =
            check(json!({"workspace": {"provider": "copy", "settings": {"base": "main"}}}))
                .unwrap_err();
        assert!(
            refused.contains("workspace.settings")
                && refused.contains("\"copy\"")
                && refused.contains("\"base\"")
                && refused.contains("takes none"),
            "{refused}"
        );
        let refused =
            check(json!({"workspace": {"provider": "git", "settings": {"nope": 1}}})).unwrap_err();
        assert!(
            refused.contains("\"git\"") && refused.contains("base, branch"),
            "{refused}"
        );
    }

    #[test]
    fn an_agents_settings_are_limited_to_its_section() {
        let schema = record_schema();
        let reports = reports();
        assert_eq!(
            check_provider_settings(
                &schema,
                &json!({"handler": "claude", "handler_settings": {"allowed_tools": []}}),
                &reports
            ),
            Ok(())
        );
        let refused = check_provider_settings(
            &schema,
            &json!({"handler": "claude", "handler_settings": {"program": "x"}}),
            &reports,
        )
        .unwrap_err();
        assert!(
            refused.contains("\"claude\"") && refused.contains("\"program\""),
            "{refused}"
        );
    }

    #[test]
    fn a_provider_no_host_reports_is_refused_only_when_hosts_report_its_kind() {
        let schema = record_schema();
        let refused = check_provider_settings(
            &schema,
            &json!({"workspace": {"provider": "worktree"}}),
            &reports(),
        )
        .unwrap_err();
        assert!(
            refused.contains("\"worktree\"") && refused.contains("copy, git"),
            "{refused}"
        );
        // Nothing reported: nobody can judge it.
        assert_eq!(
            check_provider_settings(
                &schema,
                &json!({"workspace": {"provider": "worktree"}}),
                &[]
            ),
            Ok(())
        );
    }

    #[test]
    fn settings_beside_the_providers_name_are_checked_too() {
        let schema = guatiao_value(json!({"type": "object", "properties": {
            "provider": {"type": "string", "format": "provider:ai6_safehouse"},
            "settings": {"type": "object", "format": "flat-settings-of:provider"}
        }}));
        let reports = reports();
        assert_eq!(
            check_provider_settings(
                &schema,
                &json!({"provider": "git", "base": "main"}),
                &reports
            ),
            Ok(())
        );
        let refused = check_provider_settings(
            &schema,
            &json!({"provider": "git", "colour": "red"}),
            &reports,
        )
        .unwrap_err();
        assert!(
            refused.contains("\"git\"") && refused.contains("\"colour\""),
            "{refused}"
        );
    }

    /// The responses the catalog and the validator give today, written down as they were produced.
    #[test]
    fn the_catalog_and_the_validator_answer_as_they_always_did() {
        let schema = record_schema();
        let reports = reports();
        let check =
            |definition: serde_json::Value| check_provider_settings(&schema, &definition, &reports);
        assert_eq!(
            check(json!({"workspace": {"provider": "git", "settings": {"base": "main"}}})),
            Ok(())
        );
        assert_eq!(
            check(json!({"workspace": {"provider": "git", "settings": {"nope": 1}}})),
            Err("workspace.settings: provider \"git\" has no setting \"nope\" (it takes base, branch)"
                .to_owned())
        );
        assert_eq!(
            check(json!({"workspace": {"provider": "copy", "settings": {"base": "main"}}})),
            Err(
                "workspace.settings: provider \"copy\" has no setting \"base\" (it takes none)"
                    .to_owned()
            )
        );
        assert_eq!(
            check(json!({"workspace": {"provider": "worktree"}})),
            Err(
                "workspace.provider: no host reports a provider \"worktree\" of kind \
                 ai6_safehouse (they report copy, git)"
                    .to_owned()
            )
        );
        // A value of the wrong type for a declared key is not looked at: only the key is.
        assert_eq!(
            check(json!({"workspace": {"provider": "git", "settings": {"base": 7}}})),
            Ok(())
        );

        let entry = entry(
            "git",
            "ai6_safehouse",
            Some(json!({"properties": {"base": {"title": "Base"}}})),
        );
        assert_eq!(
            serde_json::to_string(&entry).unwrap(),
            r#"{"id":"git","name":"git","version":"0","kinds":["ai6_safehouse"],"schema":{"properties":{"base":{"title":"Base"}}},"digest":""}"#
        );
        assert_eq!(
            serde_json::to_string(&entry.clone().without_schema()).unwrap(),
            r#"{"id":"git","name":"git","version":"0","kinds":["ai6_safehouse"],"schema_omitted":true,"digest":""}"#
        );
        let back: ProviderEntry = serde_json::from_str(
            r#"{"id":"git","name":"git","version":"0","kinds":["ai6_safehouse"],"schema":{"properties":{"base":{"title":"Base"}}},"digest":""}"#,
        )
        .unwrap();
        assert_eq!(back, entry);
    }

    #[test]
    fn a_value_the_providers_schema_does_not_accept_is_refused() {
        let schema = record_schema();
        let reports = vec![(
            "worker".to_owned(),
            vec![entry(
                "git",
                "ai6_safehouse",
                Some(json!({"type": "object", "properties": {
                    "base": {"type": "string"},
                    "retries": {"type": "integer", "minimum": 0}
                }})),
            )],
        )];
        let check = |settings: serde_json::Value| {
            check_provider_settings(
                &schema,
                &json!({"workspace": {"provider": "git", "settings": settings}}),
                &reports,
            )
        };
        assert_eq!(check(json!({"base": "main", "retries": 2})), Ok(()));
        let refused = check(json!({"base": 7})).unwrap_err();
        assert!(
            refused.starts_with("workspace.settings: provider \"git\" setting \"base\": ")
                && refused.contains("expects"),
            "{refused}"
        );
        let refused = check(json!({"retries": -1})).unwrap_err();
        assert!(refused.contains("\"retries\""), "{refused}");
    }

    #[test]
    fn a_settings_format_names_its_sibling_and_section() {
        assert_eq!(
            settings_of("settings-of:handler#agent"),
            Some(("handler", Some("agent")))
        );
        assert_eq!(
            settings_of("settings-of:provider"),
            Some(("provider", None))
        );
        assert_eq!(settings_of("provider:ai6_safehouse"), None);
    }
}
