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
    /// The kinds of account it offers, read from `offers()` of an `account_provider` built with no
    /// configuration; empty for any other provider, and for one whose `offers()` failed (`unavailable`
    /// says why).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub account_kinds: Vec<AccountKindEntry>,
    /// `sha256:HEX` of this entry's schema, form and account kinds, to tell a changed provider
    /// without reading them.
    pub digest: String,
}

/// One kind of account an account provider offers, as `offers()` describes it: what a person
/// is asked when adding an account of it, and what it provides.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountKindEntry {
    /// The kind's ID, such as `anthropic-api-key`.
    pub id: String,
    /// Its name for people.
    pub title: String,
    /// What it is, for people.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// The schema of the kind's settings: a credential is a property marked `x-sensitive`, and
    /// its key is the credential's key. Absent when the entry was shortened
    /// ([`ProviderEntry::without_schema`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<SerdeValue>,
    /// Guatiao's form over that schema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<SerdeValue>,
    /// The standards an account of the kind provides (`anthropic-api`, `openai-api`). Empty when
    /// the kind's settings pick them, or when only its own harness takes it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub provides: Vec<String>,
    /// The addresses the kind talks to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub endpoints: Vec<AccountKindEndpoint>,
    /// Whether the account is an API key or auth token.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub key: bool,
    /// Whether the provider renews its credentials with no model turn.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub renews: bool,
    /// What using the kind weakens, shown when an account is added and logged at Run start.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<String>,
    /// The ways to sign in to make an account of the kind.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub logins: Vec<AccountKindLogin>,
}

/// An address an account kind talks to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountKindEndpoint {
    /// What it is for (`model_api`, `auth`, `proxy`).
    pub purpose: String,
    /// The setting that holds it; absent when the harness fixes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The address used when the setting is absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
}

/// A way to sign in to make an account of a kind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountKindLogin {
    /// The method's ID.
    pub id: String,
    /// Its name for people.
    pub title: String,
    /// The schema of what it asks first; absent when it asks nothing or the entry was shortened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inputs: Option<SerdeValue>,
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
        self.schema_omitted = self.schema.is_some()
            || self.form.is_some()
            || self.account_kinds.iter().any(|kind| kind.form.is_some())
            || self.schema_omitted;
        self.schema = None;
        self.form = None;
        // A kind keeps its settings schema, which is what tells a credential from a plain setting; only the
        // forms and the sign-in inputs go.
        for kind in &mut self.account_kinds {
            kind.form = None;
            for login in &mut kind.logins {
                login.inputs = None;
            }
        }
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

/// The prefix of the `format` of a field that chooses one of the kinds of account an account
/// provider offers: `account-kind:provider` names the sibling field that holds the provider. With
/// that sibling empty, the provider is the one AI6's table of kinds names; the harness's own kinds
/// need none. A `settings-of:kind` field then holds that kind's settings.
pub const ACCOUNT_KIND_FORMAT: &str = "account-kind:";

/// The Guatiao kind of the providers an account's `provider` field chooses.
pub const ACCOUNT_PROVIDER_KIND: &str = "account_provider";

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
    walk(field.kind(), &held, reports, "", false)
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

/// The setting of a record that lets its account credentials be written in it.
const ALLOW_INLINE: &str = "allow_inline_credentials";

/// The provider field a `account-kind:<provider field>` format names.
fn account_kind_provider(format: &str) -> Option<&str> {
    format.strip_prefix(ACCOUNT_KIND_FORMAT)
}

/// The provider field that the field `sibling` of an object names through its `account-kind:`
/// format.
fn kind_provider_field(fields: &[FieldRef<'_>], sibling: &str) -> Option<String> {
    let field = fields.iter().find(|field| field.key() == sibling)?;
    let format = format_of(field)?;
    account_kind_provider(&format).map(str::to_owned)
}

fn walk(
    kind: KindRef<'_>,
    value: &Value,
    reports: &Reports,
    path: &str,
    inline: bool,
) -> Result<(), String> {
    if let Some(map) = TryAsRef::<Map>::try_as_ref(value) {
        // A record that allows inline credentials allows them in everything below it.
        let inline = inline
            || map
                .get(ALLOW_INLINE)
                .and_then(|allowed| bool::try_from(allowed).ok())
                .unwrap_or(false);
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
            if let Some(provider_field) = account_kind_provider(&format) {
                if let Ok(chosen) = <&str>::try_from(held)
                    && !chosen.is_empty()
                {
                    check_account_kind(&here, text_of(map, provider_field), chosen, reports)?;
                }
                continue;
            }
            if let Some((sibling, section)) = settings_of(&format) {
                if TryAsRef::<Map>::try_as_ref(held).is_some() {
                    if let Some(provider_field) = kind_provider_field(&fields, sibling) {
                        let settings =
                            ChosenSettings::from_value(held).map_err(|error| error.to_string())?;
                        if let Some(chosen) = text_of(map, sibling) {
                            check_kind_settings(
                                &here,
                                text_of(map, &provider_field),
                                chosen,
                                &settings,
                                reports,
                                inline,
                            )?;
                        }
                        continue;
                    }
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
            walk(member, held, reports, &here, inline)?;
        }
        return Ok(());
    }
    if let Ok(items) = <&[Value]>::try_from(value) {
        let inner = kind.items();
        for (index, item) in items.iter().enumerate() {
            walk(inner, item, reports, &format!("{path}[{index}]"), inline)?;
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

/// The provider that keeps accounts of `kind`: the one the account names, else the one AI6's table
/// of kinds names. `None` for a kind the table does not know.
fn account_provider_of<'a>(named: Option<&'a str>, kind: &'a str) -> Option<&'a str> {
    named
        .filter(|provider| !provider.is_empty())
        .or_else(|| crate::directorates::q::default_provider_of(kind))
}

/// The entry of the account provider `provider` that some host reports.
fn account_entry<'a>(provider: &str, reports: &'a Reports) -> Option<&'a ProviderEntry> {
    serving(ACCOUNT_PROVIDER_KIND, reports).find(|entry| entry.id == provider)
}

/// The kind `kind` of the account provider `provider`, as some host reports it; the other providers that
/// offer it when this one does not, so the refusal can name them.
fn offered<'a>(
    provider: &str,
    kind: &str,
    reports: &'a Reports,
) -> Result<Option<&'a AccountKindEntry>, Vec<&'a str>> {
    let entry = serving(ACCOUNT_PROVIDER_KIND, reports)
        .filter(|entry| entry.id == provider)
        .find_map(|entry| entry.account_kinds.iter().find(|held| held.id == kind));
    if entry.is_some() {
        return Ok(entry);
    }
    // A host that lists the provider but not its kinds (the entry was shortened, or its `offers()`
    // failed) leaves the kind to nobody.
    let silent = serving(ACCOUNT_PROVIDER_KIND, reports)
        .any(|held| held.id == provider && held.account_kinds.is_empty());
    if silent {
        return Ok(None);
    }
    let mut others: Vec<&str> = serving(ACCOUNT_PROVIDER_KIND, reports)
        .filter(|held| held.account_kinds.iter().any(|offered| offered.id == kind))
        .map(|held| held.id.as_str())
        .collect();
    others.sort_unstable();
    others.dedup();
    Err(others)
}

/// The settings schema of the kind `kind` of an account provider, as some host reports it: the provider the account
/// names, else the one AI6's table of kinds names. `None` for one of the harness's own kinds, a kind no host reports
/// and an entry that was shortened.
#[must_use]
pub fn account_kind_schema(provider: Option<&str>, kind: &str, reports: &Reports) -> Option<Value> {
    let provider = account_provider_of(provider, kind)?;
    reported_kind(provider, kind, reports)?
        .settings
        .as_deref()
        .cloned()
}

/// The kind `kind` of the account provider `provider`, as some host reports it.
pub(crate) fn reported_kind<'a>(
    provider: &str,
    kind: &str,
    reports: &'a Reports,
) -> Option<&'a AccountKindEntry> {
    offered(provider, kind, reports).ok().flatten()
}

/// Refuses an account's `kind` that its provider does not offer. The harness's own kinds take no
/// provider; any other needs one, named or from AI6's table.
fn check_account_kind(
    path: &str,
    named: Option<&str>,
    kind: &str,
    reports: &Reports,
) -> Result<(), String> {
    let named = named.filter(|provider| !provider.is_empty());
    if crate::directorates::q::AccountKind::parse(kind).is_some() {
        return match named {
            Some(provider) => Err(format!(
                "{path}: kind {kind:?} is the harness's own and takes no provider (the account names {provider:?})"
            )),
            None => Ok(()),
        };
    }
    let Some(provider) = account_provider_of(named, kind) else {
        return Err(format!(
            "{path}: kind {kind:?} is no kind AI6 keeps a provider for: name the account provider that offers it"
        ));
    };
    check_installed(path, ACCOUNT_PROVIDER_KIND, provider, reports)?;
    if account_entry(provider, reports).is_none() {
        return Ok(());
    }
    match offered(provider, kind, reports) {
        Ok(_) => Ok(()),
        Err(others) => Err(format!(
            "{path}: provider {provider:?} offers no kind {kind:?}{}",
            if others.is_empty() {
                String::new()
            } else {
                format!(" (offered by {})", others.join(", "))
            }
        )),
    }
}

/// Judges the settings of an account against its kind's schema as the hosts report it. A property the
/// schema marks `x-sensitive` is a credential: it holds `{ secret = "<name>" }`, and a value written in
/// the record, or an inline `{ provider, key }` reference, is refused unless `inline` allows it.
fn check_kind_settings(
    path: &str,
    named: Option<&str>,
    kind: &str,
    settings: &ChosenSettings,
    reports: &Reports,
    inline: bool,
) -> Result<(), String> {
    if crate::directorates::q::AccountKind::parse(kind).is_some() {
        return match settings.iter().next() {
            Some((key, _)) => Err(format!(
                "{path}: kind {kind:?} is the harness's own and takes no settings (it has {key:?})"
            )),
            None => Ok(()),
        };
    }
    let Some(provider) = account_provider_of(named, kind) else {
        return Ok(());
    };
    // No host describes the kind's settings, so nothing says which is a credential: only a reference to a named
    // secret is stored while the record does not allow a value written in it.
    let Ok(Some(held)) = offered(provider, kind, reports) else {
        return check_unjudged(path, kind, settings, inline);
    };
    let Some(schema_value) = held.settings.as_deref() else {
        return check_unjudged(path, kind, settings, inline);
    };
    check_kind_schema(path, provider, kind, schema_value, settings, inline)
}

/// Settings of a kind no host describes: each is `{ secret = "<name>" }`, unless the record allows a value in it.
fn check_unjudged(
    path: &str,
    kind: &str,
    settings: &ChosenSettings,
    inline: bool,
) -> Result<(), String> {
    for (key, value) in settings.iter() {
        if <&str>::try_from(value) == Ok(crate::directorates::m::provider_secrets::REDACTED) {
            return Err(format!(
                "{path}: {key:?} of kind {kind:?} holds the placeholder a read shows in a credential's place, with no stored value to put back"
            ));
        }
    }
    if inline {
        return Ok(());
    }
    for (key, value) in settings.iter() {
        if !named_secret(value) {
            return Err(format!(
                "{path}: {key:?} of kind {kind:?} holds a value written in the record, and no host describes the kind, so it may be a credential: name a secret as {{ secret = \"<name>\" }}, or turn allow_inline_credentials on for the record"
            ));
        }
    }
    Ok(())
}

/// Whether `value` is `{ secret = "<name>" }` and nothing else.
fn named_secret(value: &Value) -> bool {
    TryAsRef::<Map>::try_as_ref(value).is_some_and(|reference| {
        reference.len() == 1
            && reference
                .get("secret")
                .and_then(|name| <&str>::try_from(name).ok())
                .is_some_and(|name| !name.is_empty())
    })
}

/// The keys of `schema`, a kind's settings schema, that hold a credential: the properties it marks `x-sensitive`.
#[must_use]
pub fn credential_keys(schema: &Value) -> Vec<String> {
    SchemaRef::new(schema)
        .map(|schema| {
            schema
                .fields()
                .filter(FieldRef::is_sensitive)
                .map(|field| field.key().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// Judges `settings` against `schema`, the settings schema of the kind `kind` of `provider`: every key is one the
/// schema declares, every value is what it accepts, and a credential is a secret reference (or, with `inline`, a
/// value written in the record).
///
/// # Errors
///
/// A message naming `path`, the provider, the kind and the key, never a value.
pub fn check_kind_schema(
    path: &str,
    provider: &str,
    kind: &str,
    schema_value: &Value,
    settings: &ChosenSettings,
    inline: bool,
) -> Result<(), String> {
    let schema = SchemaRef::new(schema_value);
    let allowed: Vec<FieldRef<'_>> = schema
        .as_ref()
        .map(|schema| schema.fields().collect())
        .unwrap_or_default();
    for (key, value) in settings.iter() {
        let Some(field) = allowed.iter().find(|field| field.key() == key) else {
            let names: Vec<&str> = allowed.iter().map(FieldRef::key).collect();
            let has = if names.is_empty() {
                "it takes none".to_owned()
            } else {
                format!("it takes {}", names.join(", "))
            };
            return Err(format!(
                "{path}: provider {provider:?} kind {kind:?} has no setting {key:?} ({has})"
            ));
        };
        if field.is_sensitive() {
            check_credential(path, provider, kind, key, value, inline)?;
        } else {
            validate_value(*field, value).map_err(|error| {
                format!("{path}: provider {provider:?} kind {kind:?} setting {key:?}: {error}")
            })?;
        }
    }
    Ok(())
}

/// A credential of an account: a reference to a named secret, or, where the record allows it, a
/// value or a reference of its own.
fn check_credential(
    path: &str,
    provider: &str,
    kind: &str,
    key: &str,
    value: &Value,
    inline: bool,
) -> Result<(), String> {
    if named_secret(value) {
        return Ok(());
    }
    match <&str>::try_from(value) {
        Ok(text) if text == crate::directorates::m::provider_secrets::REDACTED => Err(format!(
            "{path}: {key:?} of provider {provider:?} kind {kind:?} is a credential and holds the placeholder a read shows in its place, with no stored value to put back: name a secret as {{ secret = \"<name>\" }}"
        )),
        Ok(_) if inline => Ok(()),
        Ok(_) => Err(format!(
            "{path}: {key:?} of provider {provider:?} kind {kind:?} is a credential and holds a value written in the record: name a secret as {{ secret = \"<name>\" }}, \
             or turn allow_inline_credentials on for the record"
        )),
        Err(_) => Err(format!(
            "{path}: {key:?} of provider {provider:?} kind {kind:?} is a credential: name a secret as {{ secret = \"<name>\" }} (a reference of any other form is not read for an account)"
        )),
    }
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
            account_kinds: Vec::new(),
            digest: String::new(),
        }
    }

    /// An account provider that offers `kinds`, each with the settings schema of `x-sensitive` credentials and plain
    /// settings given.
    fn account_provider(id: &str, kinds: &[(&str, serde_json::Value)]) -> ProviderEntry {
        let mut entry = entry(id, ACCOUNT_PROVIDER_KIND, None);
        entry.account_kinds = kinds
            .iter()
            .map(|(kind, schema)| AccountKindEntry {
                id: (*kind).to_owned(),
                title: (*kind).to_owned(),
                description: String::new(),
                settings: Some(SerdeValue::from(guatiao_value(schema.clone()))),
                form: None,
                provides: vec!["anthropic-api".to_owned()],
                endpoints: Vec::new(),
                key: true,
                renews: false,
                notices: Vec::new(),
                logins: Vec::new(),
            })
            .collect();
        entry
    }

    /// The `Account` of a pool record: a provider, a kind and the kind's settings, as `AccountForm` is.
    fn pool_schema() -> Value {
        guatiao_value(json!({"type": "object", "properties": {
            "allow_inline_credentials": {"type": "boolean"},
            "account": {"type": "object", "additionalProperties": {
                "type": "object", "properties": {
                    "provider": {"type": ["string", "null"], "format": "provider:account_provider"},
                    "kind": {"type": "string", "format": "account-kind:provider"},
                    "settings": {"type": "object", "format": "settings-of:kind"}
                }
            }}
        }}))
    }

    fn gateway_kind() -> serde_json::Value {
        json!({"type": "object", "properties": {
            "api_key": {"type": "string", "x-sensitive": true},
            "base_url": {"type": "string"}
        }})
    }

    fn account_reports() -> Vec<(String, Vec<ProviderEntry>)> {
        vec![(
            "worker".to_owned(),
            vec![
                account_provider("gateway_accounts", &[("test-gateway", gateway_kind())]),
                account_provider(
                    "anthropic_accounts",
                    &[("anthropic-api-key", gateway_kind())],
                ),
            ],
        )]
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
    fn an_accounts_settings_are_its_kinds_own_and_a_credential_is_a_named_secret() {
        let schema = pool_schema();
        let reports = account_reports();
        let check = |account: serde_json::Value| {
            check_provider_settings(&schema, &json!({"account": {"a": account}}), &reports)
        };
        assert_eq!(
            check(
                json!({"provider": "gateway_accounts", "kind": "test-gateway", "settings": {
                    "base_url": "http://x.example", "api_key": {"secret": "team"}
                }})
            ),
            Ok(())
        );
        // The table of kinds names the provider of a kind no account names one for.
        assert_eq!(
            check(
                json!({"kind": "anthropic-api-key", "settings": {"api_key": {"secret": "team"}}})
            ),
            Ok(())
        );
        let refused = check(
            json!({"provider": "gateway_accounts", "kind": "test-gateway",
            "settings": {"nope": 1}}),
        )
        .unwrap_err();
        assert!(
            refused.contains("account.a.settings")
                && refused.contains("\"gateway_accounts\"")
                && refused.contains("\"nope\"")
                && refused.contains("api_key, base_url"),
            "{refused}"
        );
        let refused = check(json!({"provider": "gateway_accounts", "kind": "anthropic-api-key"}))
            .unwrap_err();
        assert!(
            refused.contains("offers no kind \"anthropic-api-key\"")
                && refused.contains("offered by anthropic_accounts"),
            "the providers that do offer it are named: {refused}"
        );
        let refused = check(json!({"kind": "no-such-kind"})).unwrap_err();
        assert!(refused.contains("name the account provider"), "{refused}");
        // A value of the wrong type for a plain setting is refused.
        let refused = check(
            json!({"provider": "gateway_accounts", "kind": "test-gateway",
            "settings": {"base_url": 7}}),
        )
        .unwrap_err();
        assert!(refused.contains("\"base_url\""), "{refused}");
    }

    #[test]
    fn the_harness_s_own_kinds_take_no_provider_and_no_settings() {
        let schema = pool_schema();
        let reports = account_reports();
        let check = |account: serde_json::Value| {
            check_provider_settings(&schema, &json!({"account": {"a": account}}), &reports)
        };
        assert_eq!(check(json!({"kind": "claude-oauth-token"})), Ok(()));
        assert_eq!(check(json!({"kind": "harness-login"})), Ok(()));
        let refused = check(json!({"kind": "config-dir", "settings": {"dir": "/x"}})).unwrap_err();
        assert!(refused.contains("takes no settings"), "{refused}");
        let refused =
            check(json!({"kind": "config-dir", "provider": "gateway_accounts"})).unwrap_err();
        assert!(refused.contains("takes no provider"), "{refused}");
    }

    #[test]
    fn a_credential_written_in_a_record_is_refused_unless_the_record_allows_it() {
        let schema = pool_schema();
        let reports = account_reports();
        let account = |allow: bool, key: serde_json::Value| {
            check_provider_settings(
                &schema,
                &json!({"allow_inline_credentials": allow, "account": {"a": {
                    "provider": "gateway_accounts", "kind": "test-gateway",
                    "settings": {"api_key": key}
                }}}),
                &reports,
            )
        };
        let refused = account(false, json!("sk-planted-credential")).unwrap_err();
        assert!(
            refused.contains("\"api_key\"") && refused.contains("allow_inline_credentials"),
            "{refused}"
        );
        assert!(
            !refused.contains("sk-planted-credential"),
            "never the value: {refused}"
        );
        // A reference of another form is never read for an account, whatever the record says.
        for allowed in [false, true] {
            let refused = account(allowed, json!({"provider": "file", "key": "k"})).unwrap_err();
            assert!(
                refused.contains("a reference of any other form"),
                "{refused}"
            );
        }
        assert_eq!(account(true, json!("sk-planted-credential")), Ok(()));
        let refused = account(true, json!("<redacted>")).unwrap_err();
        assert!(refused.contains("placeholder"), "{refused}");
        let refused = account(true, json!(7)).unwrap_err();
        assert!(refused.contains("name a secret"), "{refused}");
        assert_eq!(account(false, json!({"secret": "team"})), Ok(()));
        let refused = account(false, json!({"secret": ""})).unwrap_err();
        assert!(refused.contains("name a secret"), "{refused}");
    }

    #[test]
    fn a_kind_no_host_describes_stores_only_named_secrets_and_a_shortened_entry_still_judges() {
        let schema = pool_schema();
        // Nothing reported: nobody can say which setting is a credential, so only references to named secrets are
        // stored until the record allows a value in it.
        let unjudged = |allow: bool, settings: serde_json::Value| {
            check_provider_settings(
                &schema,
                &json!({"allow_inline_credentials": allow, "account": {"a": {
                    "provider": "gateway_accounts", "kind": "test-gateway", "settings": settings}}}),
                &[],
            )
        };
        let refused = unjudged(false, json!({"api_key": "sk-planted-credential"})).unwrap_err();
        assert!(
            refused.contains("\"api_key\"") && !refused.contains("sk-planted-credential"),
            "{refused}"
        );
        assert_eq!(
            unjudged(false, json!({"api_key": {"secret": "team"}})),
            Ok(())
        );
        assert_eq!(
            unjudged(true, json!({"api_key": "sk-planted-credential"})),
            Ok(())
        );
        let entry = account_provider("gateway_accounts", &[("test-gateway", gateway_kind())]);
        let whole = serde_json::to_value(&entry).unwrap();
        assert_eq!(whole["account_kinds"][0]["id"], "test-gateway");
        assert!(whole["account_kinds"][0]["settings"].is_object());
        let back: ProviderEntry = serde_json::from_value(whole).unwrap();
        assert_eq!(back, entry);
        let shortened = entry.without_schema();
        assert_eq!(shortened.account_kinds[0].id, "test-gateway");
        assert!(
            shortened.account_kinds[0].settings.is_some(),
            "the schema that tells a credential from a setting stays"
        );
        // A shortened entry still judges: a credential written in the record is refused, and an unknown key too.
        let reports = [("worker".to_owned(), vec![shortened])];
        let refused = check_provider_settings(
            &schema,
            &json!({"account": {"a": {"provider": "gateway_accounts", "kind": "test-gateway",
                "settings": {"api_key": "sk-planted-credential"}}}}),
            &reports,
        )
        .unwrap_err();
        assert!(refused.contains("allow_inline_credentials"), "{refused}");
        let refused = check_provider_settings(
            &schema,
            &json!({"account": {"a": {"provider": "gateway_accounts", "kind": "test-gateway",
                "settings": {"anything": 1}}}}),
            &reports,
        )
        .unwrap_err();
        assert!(refused.contains("\"anything\""), "{refused}");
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
