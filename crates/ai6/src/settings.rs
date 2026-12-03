//! Every setting a person writes, read from the one declaration on its struct.
//!
//! A section is named by a dotted path: `provider`, `registry` and `oo.chat` are
//! sections of `ai6.cfg`, and `record.station.scheduler` or `record.operation.issues` are parts
//! of a record kind. `ai6 config schema [SECTION]` prints one, and [`reference`](mod@reference) writes the tables
//! of the narrative docs and what Outer Office reads from the same schemas.

pub mod reference;
mod wire_dart;

use guatiao::schema::{FieldRef, KindRef, SchemaRef};
use guatiao::{Schema, Value};

use crate::bootstrap::Bootstrap;
use crate::directorates::m::assistant::AssistantSettings;
use crate::directorates::m::charges::ChargeDefinition;
use crate::directorates::m::compartments::CompartmentSettings;
use crate::directorates::m::config::{RegistryRecord, StationRuntime, UnexRecord};
use crate::directorates::m::cover::CoverDefinition;
use crate::directorates::m::review::ReviewPolicy;
use crate::directorates::m::roster::{
    AgentDefinition, AgentRoleDefinition, OperationDefinition, RosterSettings,
};

/// A declaration's schema. A derive that cannot build its schema is a defect a test holds every
/// root to, so it reads as an empty schema here.
fn schema_of<T: Schema>() -> Value {
    T::schema().unwrap_or_else(|_| Value::null())
}

/// The prefix of each declaration, longest first so a path finds the one it is under. The empty
/// prefix is `ai6.cfg` itself.
fn roots() -> Vec<(&'static str, Value)> {
    let mut roots = vec![
        ("record.station", schema_of::<StationRuntime>()),
        ("record.unex", schema_of::<UnexRecord>()),
        ("record.assistant", schema_of::<AssistantSettings>()),
        ("record.operation", schema_of::<OperationDefinition>()),
        ("record.agent", schema_of::<AgentDefinition>()),
        ("record.role", schema_of::<AgentRoleDefinition>()),
        ("record.cover", schema_of::<CoverDefinition>()),
        ("record.roster", schema_of::<RosterSettings>()),
        ("record.compartment", schema_of::<CompartmentSettings>()),
        ("record.review", schema_of::<ReviewPolicy>()),
        ("record.charge", schema_of::<ChargeDefinition>()),
        ("record.registry", schema_of::<RegistryRecord>()),
    ];
    #[cfg(feature = "daemon")]
    roots.push((
        "record.source",
        schema_of::<crate::station::sources::InstanceKeys>(),
    ));
    roots.push(("", schema_of::<Bootstrap>()));
    roots
}

/// The member `key` of an object's schema, an optional object's among its arms.
fn member_in<'a>(kind: KindRef<'a>, key: &str) -> Option<&'a Value> {
    match kind {
        KindRef::Map(object) => SchemaRef::new(object)?
            .find(key)
            .map(|field| field.as_value()),
        KindRef::Union(_) => kind.alternatives().find_map(|arm| member_in(arm, key)),
        _ => None,
    }
}

fn member<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
    member_in(FieldRef::new("", node)?.kind(), key)
}

/// The fields of a table's schema, its own or an optional table's. A choice between shapes, as
/// a secret reference is, is one value and has none, and neither has an object that declares no
/// field.
pub(crate) fn fields(node: &Value) -> Option<Vec<FieldRef<'_>>> {
    let KindRef::Map(object) = FieldRef::new("", node)?.kind() else {
        return None;
    };
    let fields: Vec<FieldRef<'_>> = SchemaRef::new(object)?.fields().collect();
    (!fields.is_empty()).then_some(fields)
}

/// The schema of `section`, a dotted path; `None` when no setting or table has that name.
pub fn schema(section: &str) -> Option<Value> {
    for (prefix, root) in roots() {
        let rest = if prefix.is_empty() {
            Some(section)
        } else if section == prefix {
            return Some(root);
        } else {
            section
                .strip_prefix(prefix)
                .and_then(|rest| rest.strip_prefix('.'))
        };
        let Some(rest) = rest else { continue };
        if prefix.is_empty() && section.is_empty() {
            return Some(root);
        }
        let mut node = &root;
        for key in rest.split('.') {
            node = member(node, key)?;
        }
        return Some(node.clone());
    }
    None
}

/// Every section's name and title: each table of `ai6.cfg` and of every record kind.
pub fn sections() -> Vec<(String, String)> {
    fn walk(path: &str, node: &Value, found: &mut Vec<(String, String)>) {
        let Some(members) = fields(node) else { return };
        let title = FieldRef::new("", node)
            .map(|field| field.title())
            .unwrap_or_default();
        if !path.is_empty() {
            found.push((path.to_owned(), title.to_owned()));
        }
        for field in members {
            let at = if path.is_empty() {
                field.key().to_owned()
            } else {
                format!("{path}.{}", field.key())
            };
            walk(&at, field.as_value(), found);
        }
    }
    let mut found = Vec::new();
    for (prefix, root) in roots() {
        walk(prefix, &root, &mut found);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether the schema of `section` declares a field `key`.
    fn declares(section: &str, key: &str) -> bool {
        let section = schema(section).unwrap();
        member(&section, key).is_some()
    }

    #[test]
    fn a_section_is_found_by_its_path_and_lists_with_its_title() {
        assert!(declares("provider", "poll"));
        assert!(declares("record.registry.limits.runs", "records"));
        assert!(
            schema("registry.limits.runs").is_none(),
            "a bootstrap file holds no limits"
        );
        assert!(declares("record.station", "scheduler"));
        assert!(declares("record.station.scheduler", "check_in"));
        assert!(declares("record.unex.gateway", "frame_bytes"));
        assert!(declares("record.operation.issues", "create"));
        assert!(schema("record.unex.nothing").is_none());
        assert!(schema("nothing").is_none());
        let sections = sections();
        for (section, _) in &sections {
            assert!(schema(section).is_some(), "{section}");
        }
        let names: Vec<&str> = sections.iter().map(|(name, _)| name.as_str()).collect();
        for name in [
            "provider",
            "record.registry.limits.cables",
            "unex.pages",
            "station.plugins",
            "record.station.runner",
            "record.assistant.desk",
            "record.unex.text",
        ] {
            assert!(names.contains(&name), "{name}: {names:?}");
        }
        let titled = sections
            .iter()
            .find(|(name, _)| name == "record.station.scheduler")
            .unwrap();
        assert_eq!(titled.1, "The scheduler");
    }
}
