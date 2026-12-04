//! The records a person writes, read and shown from one declaration: the type's derives.
//!
//! A document or a stored definition becomes a [`guatiao::Value`] at the format boundary, and
//! the type comes from that value, so every format, the forms and the wire read one shape. A
//! refusal names the key, never the value.

use guatiao::schema::SchemaDoc;
use guatiao::{FromValue, Map, ToValue, TryAsMut};
use guatiao_intake::{Screen, check};
use guatiao_serde::{SerdeValue, Serializable, from_serde};
use serde::Serialize;
use serde::de::{Deserializer, IntoDeserializer as _};

use crate::directorates::m::access::{
    RuleDef,
    forms::{AccountGroups, NamedRole, NewAccount},
};
use crate::directorates::m::assistant::AssistantSettings;
use crate::directorates::m::charges::ChargeDefinition;
use crate::directorates::m::compartments::CompartmentSettings;
use crate::directorates::m::config::ConfigRecord;
use crate::directorates::m::cover::CoverDefinition;
use crate::directorates::m::family_forms::{
    CablesForm, LoadoutForm, McpForm, OverlayForm, PluginForm, PoolForm, SandboxForm, SecretForm,
    SecretProviderForm, TheaterForm, TlsForm,
};
use crate::directorates::m::review::ReviewPolicy;
use crate::directorates::m::roster::{
    AgentDefinition, AgentRole, AgentRoleDefinition, FragmentDefinition, OperationDefinition,
    RosterSettings,
};
use crate::wire::OpaqueJson;

/// `T` from a value.
pub(crate) fn from_value<T: FromValue>(value: &guatiao::Value) -> Result<T, String> {
    T::from_value(value).map_err(|error| error.to_string())
}

/// `T` from a definition as a record holds it: any serde reader of it, such as a JSON value.
///
/// # Errors
///
/// Names the first key that is not acceptable, never its value.
pub fn from_json<'de, T: FromValue>(definition: impl Deserializer<'de>) -> Result<T, String> {
    let value = from_serde(definition).map_err(|error| error.to_string())?;
    from_value(&value)
}

/// `T` from a definition read as it was written.
///
/// # Errors
///
/// Names the first key that is not acceptable, never its value.
pub fn from_written<T: FromValue>(definition: &OpaqueJson) -> Result<T, String> {
    from_json(definition.as_deserializer().into_deserializer())
}

/// `T` from a TOML document: the text a test writes its records in.
#[cfg(test)]
pub(crate) fn from_toml<T: FromValue>(text: &str) -> Result<T, String> {
    crate::bootstrap::format::read(std::path::Path::new("document.toml"), text)
        .map_err(|error| error.to_string())
}

/// `value` as JSON, written as a record is.
#[cfg(test)]
pub(crate) fn to_json<T: ToValue>(value: &T) -> Option<serde_json::Value> {
    let value = value.to_value().ok()?;
    serde_json::to_value(Serializable::from(&value)).ok()
}

/// `value` as the settings [`crate::bounds::looser`] compares: the record as it is written, less
/// the keys `skip` names.
pub(crate) fn settings_of<T: ToValue>(
    value: &T,
    skip: impl Fn(&str) -> bool,
) -> Option<SerdeValue> {
    let mut held = SerdeValue::new(value.to_value().ok()?);
    if let Some(table) = TryAsMut::<Map>::try_as_mut(&mut *held) {
        let skipped: Vec<String> = table
            .keys()
            .filter(|key| skip(key))
            .map(str::to_owned)
            .collect();
        for key in skipped {
            table.discard(&key);
        }
    }
    Some(held)
}

/// How the key of a record is asked for.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RecordKey {
    /// What the key is called.
    pub title: String,
    /// What it is for.
    pub description: String,
    /// The one key a family with one record has; a person does not choose it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fixed: Option<String>,
}

/// What a form needs to show one kind of record: its schema, how it is shown, and its key.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RecordForm {
    /// The record's JSON Schema, as its type declares it.
    #[serde(serialize_with = "schema_as_json")]
    pub schema: SchemaDoc,
    /// Guatiao's form over that schema: section names and each field's control.
    pub form: SerdeValue,
    /// How its key is asked for.
    pub key: RecordKey,
}

fn schema_as_json<S: serde::Serializer>(
    schema: &SchemaDoc,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let value = schema.to_value().map_err(serde::ser::Error::custom)?;
    Serializable::from(&value).serialize(serializer)
}

/// A form could not be built from its declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordFormError(String);

impl std::fmt::Display for RecordFormError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for RecordFormError {}

fn built<T: guatiao::Schema + Screen>(key: RecordKey) -> Result<RecordForm, RecordFormError> {
    let failed = |error: &dyn std::fmt::Display| RecordFormError(error.to_string());
    let schema = T::schema().map_err(|error| failed(&error))?;
    let form = T::form(guatiao::Alloc::rust()).map_err(|error| failed(&error))?;
    let (Some(schema_ref), Some(form_ref)) = (
        guatiao::schema::read::SchemaRef::new(&schema),
        guatiao_intake::FormRef::new(&form),
    ) else {
        return Err(RecordFormError(
            "a declaration did not build a schema and a form".to_owned(),
        ));
    };
    check(schema_ref, form_ref).map_err(|error| failed(&error))?;
    Ok(RecordForm {
        schema: SchemaDoc::from_value(&schema).map_err(|error| failed(&error))?,
        form: SerdeValue::from(form),
        key,
    })
}

fn named(title: &str, description: &str) -> RecordKey {
    RecordKey {
        title: title.to_owned(),
        description: description.to_owned(),
        fixed: None,
    }
}

fn the_one(title: &str) -> RecordKey {
    RecordKey {
        title: title.to_owned(),
        description: String::new(),
        fixed: Some(ConfigRecord::SINGLETON_KEY.to_owned()),
    }
}

/// `[oo]`'s schema and form, for Outer Office's settings page.
///
/// # Errors
///
/// When its declaration does not make a schema and a form that fit; a test holds it to that.
pub fn oo_settings_form() -> Result<RecordForm, RecordFormError> {
    built::<crate::bootstrap::oo::OoSettings>(the_one("Outer Office settings"))
}

/// Record editors on the access and Operation routes.
#[derive(Debug, Clone, Copy)]
pub enum EditorForm {
    /// An Operation's Agent role override.
    AgentRole,
    /// A global or Operation access role.
    AccessRole,
    /// A binding in the policy's ordered rule list.
    AccessRule,
    /// A new local account.
    Account,
    /// A change to a local account's groups.
    AccountGroups,
}

impl EditorForm {
    /// The schema and form served by the gateway and shipped with Outer Office.
    ///
    /// # Errors
    ///
    /// When the declaration fails to build a matching schema and form.
    pub fn form(self) -> Result<RecordForm, RecordFormError> {
        match self {
            Self::AgentRole => built::<AgentRole>(named("Role ID", "")).map(|form| {
                omit(
                    form,
                    &["review", "require_approval_before_done", "deliverables"],
                )
            }),
            Self::AccessRole => {
                built::<NamedRole>(named("Name", "")).map(|form| omit(form, &["description"]))
            }
            Self::AccessRule => built::<RuleDef>(the_one("Rule"))
                .map(|form| omit(form, &["editor", "changed_unix"])),
            Self::Account => built::<NewAccount>(named("Account name", "")),
            Self::AccountGroups => built::<AccountGroups>(the_one("Groups")),
        }
    }
}

/// Leaves fields managed elsewhere out of this editor's schema and form.
fn omit(mut record: RecordForm, keys: &[&str]) -> RecordForm {
    for key in keys {
        record.schema.remove_property(key);
        record.schema.set_required(key, false);
    }
    if let Some(fields) = TryAsMut::<Map>::try_as_mut(&mut *record.form)
        .and_then(|form| form.get_mut("fields"))
        .and_then(TryAsMut::<Map>::try_as_mut)
    {
        for key in keys {
            fields.remove(key);
        }
    }
    record
}

/// The gateway's forms as shipped for preview and tests.
pub(crate) fn record_forms_json() -> Result<String, String> {
    let mut forms = serde_json::Map::new();
    for (kind, record) in [
        ("operations", ConfigRecord::Operation),
        ("agents", ConfigRecord::Agent),
        ("roles", ConfigRecord::Role),
        ("covers", ConfigRecord::Cover),
        ("assistant", ConfigRecord::Assistant),
        ("roster", ConfigRecord::Roster),
        ("compartments", ConfigRecord::Compartment),
        ("reviews", ConfigRecord::Review),
        ("charges", ConfigRecord::Charge),
        ("theaters", ConfigRecord::Theater),
        ("loadouts", ConfigRecord::Loadout),
        ("sandboxes", ConfigRecord::Sandbox),
        ("mcps", ConfigRecord::Mcp),
        ("overlays", ConfigRecord::Overlay),
        ("secrets", ConfigRecord::Secret),
        ("secret_providers", ConfigRecord::SecretProvider),
        ("pools", ConfigRecord::Pool),
        ("unex", ConfigRecord::Unex),
        ("station", ConfigRecord::Station),
        ("plugins", ConfigRecord::Plugin),
        ("tls", ConfigRecord::Tls),
        ("cables", ConfigRecord::Cables),
        ("registry", ConfigRecord::Registry),
    ] {
        let form = record
            .form()
            .map_err(|error| format!("{kind}: {error}"))?
            .ok_or_else(|| format!("{kind} has no form"))?;
        forms.insert(
            kind.to_owned(),
            serde_json::to_value(form).map_err(|error| error.to_string())?,
        );
    }
    for (kind, editor) in [
        ("agent_roles", EditorForm::AgentRole),
        ("access_roles", EditorForm::AccessRole),
        ("access_rules", EditorForm::AccessRule),
        ("accounts", EditorForm::Account),
        ("account_groups", EditorForm::AccountGroups),
    ] {
        let form = editor.form().map_err(|error| format!("{kind}: {error}"))?;
        forms.insert(
            kind.to_owned(),
            serde_json::to_value(form).map_err(|error| error.to_string())?,
        );
    }
    serde_json::to_string_pretty(&forms)
        .map(|value| value + "\n")
        .map_err(|error| error.to_string())
}

impl ConfigRecord {
    /// The form of this kind of record, for a family a person edits with one.
    ///
    /// `None` for a family that has none yet.
    ///
    /// # Errors
    ///
    /// When its declaration does not make a schema and a form that fit; a test holds every
    /// family to that.
    pub fn form(self) -> Result<Option<RecordForm>, RecordFormError> {
        match self {
            Self::Operation => built::<OperationDefinition>(named(
                "Codename",
                "The name Missions and Stations know this Operation by. It cannot be changed later.",
            )),
            Self::Agent => built::<AgentDefinition>(named(
                "Codename",
                "The name Missions ask for this Agent by. It cannot be changed later.",
            )),
            Self::Role => built::<AgentRoleDefinition>(named(
                "Role name",
                "Short and without spaces, such as case-officer. It cannot be changed later.",
            )),
            Self::Fragment => built::<FragmentDefinition>(named(
                "Fragment name",
                "What a role's policy names it by, as {{fragment.NAME}}. It cannot be changed later.",
            )),
            Self::Cover => built::<CoverDefinition>(named(
                "Cover name",
                "What Operations choose this cover by. It cannot be changed later.",
            )),
            Self::Assistant => built::<AssistantSettings>(the_one("Moneypenny's settings")),
            Self::Roster => built::<RosterSettings>(the_one("Roster settings")),
            Self::Registry => built::<crate::directorates::m::config::RegistryRecord>(the_one(
                "Registry limits",
            )),
            Self::Compartment => built::<CompartmentSettings>(named(
                "Codeword",
                "What this compartment is known by, such as KESTREL. It cannot be changed later.",
            )),
            Self::Review => built::<ReviewPolicy>(named(
                "Policy name",
                "What Operations, roles and briefs choose this policy by. It cannot be changed later.",
            )),
            Self::Charge => built::<ChargeDefinition>(named(
                "Scope",
                "What the charge keeps: m, operation:<codename> or station:<id>. It cannot be changed later.",
            )),
            Self::Theater => built::<TheaterForm>(named(
                "Theater name",
                "What Operations and Missions reach this Theater by. It cannot be changed later.",
            )),
            Self::Loadout => built::<LoadoutForm>(named(
                "Agent",
                "The codename of the Agent this loadout is for. It cannot be changed later.",
            )),
            Self::Sandbox => built::<SandboxForm>(named(
                "Sandbox name",
                "What loadouts choose this profile by. It cannot be changed later.",
            )),
            Self::Mcp => built::<McpForm>(named(
                "Server name",
                "What loadouts choose this MCP server by. It cannot be changed later.",
            )),
            Self::Overlay => built::<OverlayForm>(named(
                "Overlay name",
                "What loadouts and Operations choose this overlay by: a letter, then letters,                  digits, '_', '.' or '-'. It cannot be changed later.",
            )),
            Self::Secret => built::<SecretForm>(named(
                "Secret name",
                "What loadouts lease this secret by. It cannot be changed later.",
            )),
            Self::SecretProvider => built::<SecretProviderForm>(named(
                "Instance name",
                "What secrets name this configured provider by. It cannot be changed later.",
            )),
            Self::Pool => built::<PoolForm>(named(
                "Pool name",
                "What routes and Agents choose this pool by. It cannot be changed later.",
            )),
            Self::Unex => built::<crate::directorates::m::config::UnexRecord>(the_one(
                "Universal Exports settings",
            )),
            Self::Station => built::<crate::directorates::m::config::StationRuntime>(the_one(
                "Station settings",
            )),
            Self::Plugin => built::<PluginForm>(named(
                "Library file",
                "The library's file name on the plugin path, such as ai6_claude.dll, not a path. It cannot be changed later.",
            )),
            Self::Tls => built::<TlsForm>(the_one("TLS policy")),
            Self::Cables => built::<CablesForm>(the_one("Cable relay")),
            // The access policies have pages of their own.
            Self::Access | Self::OperationAccess => return Ok(None),
        }
        .map(Some)
    }
}

#[cfg(test)]
mod tests;
