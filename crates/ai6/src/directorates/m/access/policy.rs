//! The access policy record: roles, ordered rules, the chief list and the delegation cap.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;

use guatiao::{FromValue, Schema, ToValue};
use guatiao_intake::Form;
use serde::{Deserialize, Serialize};

use super::{AccessPolicyError, OPERATION_ACTIONS};
use crate::bounds::Limit;

/// A role: the actions it grants where a rule binds it.
#[derive(
    Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToValue, FromValue, Schema, Form,
)]
#[serde(deny_unknown_fields)]
#[map(deny_unknown_fields)]
pub struct RoleDef {
    /// The actions the role grants.
    #[schema(title = "Actions", format = "access:actions")]
    pub actions: Vec<String>,
    /// What the role is for, for the people who edit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl RoleDef {
    /// A role granting `actions`, without a description.
    pub fn new(actions: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            actions: actions.into_iter().map(Into::into).collect(),
            description: None,
        }
    }
}

/// A rule: `subject` holds `role` at `scope`. Rules are tried in order and the first one that
/// matches decides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToValue, FromValue, Schema, Form)]
#[serde(deny_unknown_fields)]
#[map(deny_unknown_fields)]
pub struct RuleDef {
    /// `account:<name>`, `person:<id>` or `group:<name>`.
    #[schema(title = "Subject (a name, or account:NAME, person:ID, group:NAME)")]
    pub subject: String,
    /// `*`, or `<kind>:<id>`.
    #[schema(title = "Scope (*, operation:ID, station:ID, config:NAME)")]
    pub scope: String,
    /// The role bound.
    #[schema(title = "Role", format = "access:roles")]
    pub role: String,
    /// Whether the rule on an Operation reaches the Operations under it (default true).
    #[serde(default = "propagates", skip_serializing_if = "is_true")]
    #[map(default = propagates())]
    #[schema(title = "Reaches Operations under the scope")]
    pub propagate: bool,
    /// Who last wrote the rule, filled in by the gateway.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor: Option<String>,
    /// When it was last written, in Unix seconds, filled in by the gateway.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_unix: Option<u64>,
}

impl RuleDef {
    /// A rule binding `role` to `subject` at `scope`, reaching the Operations under it.
    pub fn new(
        subject: impl Into<String>,
        scope: impl Into<String>,
        role: impl Into<String>,
    ) -> Self {
        Self {
            subject: subject.into(),
            scope: scope.into(),
            role: role.into(),
            propagate: true,
            editor: None,
            changed_unix: None,
        }
    }
}

const fn propagates() -> bool {
    true
}

#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_true(value: &bool) -> bool {
    *value
}

/// The `[limits]` table: bounds a caller may change or lift.
#[derive(
    Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToValue, FromValue, Schema,
)]
#[serde(deny_unknown_fields)]
#[map(deny_unknown_fields)]
pub struct LimitsDef {
    /// How many Operations above a resource one request may name: a number, or `"none"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[map(default, with = ancestors_field)]
    pub ancestors: Ancestors,
}

/// How many Operations above a resource one request may name: a whole number that fits a `u32`,
/// or the word `"none"` for no bound. Unlike [`Limit`], a `null` is not a value here: it reads as
/// the field being absent, so the default applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AncestorLimit {
    /// No bound, written `"none"`.
    Unbounded,
    /// At most this many.
    At(u32),
}

impl AncestorLimit {
    const NONE: &'static str = "none";

    /// The bound as the role authorizer takes it.
    pub(crate) fn limit(self) -> coqui_access::Limit {
        match self {
            Self::Unbounded => coqui_access::Limit::UNBOUNDED,
            Self::At(count) => coqui_access::Limit::at(count),
        }
    }
}

const ANCESTORS_EXPECTED: &str = "a whole number, 0 or more, or \"none\"";

impl Serialize for AncestorLimit {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Unbounded => serializer.serialize_str(Self::NONE),
            Self::At(count) => serializer.serialize_u32(*count),
        }
    }
}

impl<'de> Deserialize<'de> for AncestorLimit {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::{self, Visitor};

        struct Reader;

        impl Visitor<'_> for Reader {
            type Value = AncestorLimit;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(ANCESTORS_EXPECTED)
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> Result<AncestorLimit, E> {
                u32::try_from(value)
                    .map(AncestorLimit::At)
                    .map_err(|_| E::custom("limits.ancestors is out of range"))
            }

            fn visit_i64<E: de::Error>(self, value: i64) -> Result<AncestorLimit, E> {
                u64::try_from(value)
                    .map_err(|_| E::custom("limits.ancestors is out of range"))
                    .and_then(|value| self.visit_u64(value))
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<AncestorLimit, E> {
                if value == AncestorLimit::NONE {
                    Ok(AncestorLimit::Unbounded)
                } else {
                    Err(E::invalid_value(de::Unexpected::Str(value), &self))
                }
            }
        }

        deserializer.deserialize_any(Reader)
    }
}

/// The `[limits] ancestors` field: absent, or an [`AncestorLimit`].
pub type Ancestors = Option<AncestorLimit>;

/// `[limits] ancestors` as a form field: a whole number that fits a `u32`, or the word for no
/// bound, through serde as the file formats read it.
mod ancestors_field {
    pub(super) use guatiao_serde::adapt::{from_value, to_value_in};

    pub(super) fn kind(alloc: guatiao::Alloc) -> guatiao::schema::KindBuilder {
        use guatiao::schema::KindBuilder;
        KindBuilder::union_in(
            alloc,
            vec![
                KindBuilder::int_bounds_in(alloc, Some(0), Some(i64::from(u32::MAX))),
                KindBuilder::enumeration_in(alloc, &[(super::AncestorLimit::NONE, "No limit")]),
            ],
        )
    }
}

/// The global access policy: the record `access`.
///
/// Its file form is `[role.<name>]` tables, ordered `[[rule]]` entries, and the top-level
/// `chief` and `delegable` lists. A stored role or rule may not name `chief`, which is built
/// in.
#[non_exhaustive]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, FromValue, Schema)]
#[serde(deny_unknown_fields)]
#[map(deny_unknown_fields)]
pub struct AccessPolicy {
    /// The roles by name.
    #[serde(default, rename = "role", skip_serializing_if = "BTreeMap::is_empty")]
    #[map(default, rename = "role")]
    pub roles: BTreeMap<String, RoleDef>,
    /// The rules; their order is their meaning.
    #[serde(default, rename = "rule", skip_serializing_if = "Vec::is_empty")]
    #[map(default, rename = "rule")]
    pub rules: Vec<RuleDef>,
    /// The Operation actions an Operation's own roles may hold; `None` is the default
    /// ([`default_delegable`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegable: Option<Vec<String>>,
    /// Subjects that are chief, before every stored rule.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[map(default)]
    pub chief: Vec<String>,
    /// Bounds on evaluation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<LimitsDef>,
}

/// The actions an Operation's roles may hold unless the policy says otherwise: every Operation
/// action but those that must not be delegated by default ([`NOT_DELEGABLE`]).
pub fn default_delegable() -> Vec<String> {
    OPERATION_ACTIONS
        .iter()
        .filter(|action| !NOT_DELEGABLE.contains(action))
        .map(|action| (*action).to_owned())
        .collect()
}

/// The Operation actions the default cap withholds.
pub const NOT_DELEGABLE: [&str; 5] = [
    "access.manage",
    "approval.class",
    "compartment.cover",
    "mission.delete",
    "run.delete",
];

impl AccessPolicy {
    /// Reads a policy document.
    ///
    /// # Errors
    ///
    /// Returns an error when the text is over `max_bytes` (`[provider] access_policy_bytes`) or
    /// is not the policy format.
    pub fn from_toml(source: &str, max_bytes: Limit) -> Result<Self, AccessPolicyError> {
        Self::check_bytes(source.len(), max_bytes)?;
        toml::from_str(source)
            .map_err(|error| AccessPolicyError(format!("invalid access policy: {error}")))
    }

    /// Reads a policy from its record.
    ///
    /// # Errors
    ///
    /// Returns an error when the record is not the policy format.
    pub fn from_record(
        record: &crate::directorates::m::config::StoredRecord,
    ) -> Result<Self, AccessPolicyError> {
        record
            .read()
            .map_err(|reason| AccessPolicyError(format!("invalid access policy: {reason}")))
    }

    pub(crate) fn check_bytes(bytes: usize, max_bytes: Limit) -> Result<(), AccessPolicyError> {
        if max_bytes.allows(bytes) {
            Ok(())
        } else {
            Err(AccessPolicyError(format!(
                "access policy exceeds the {max_bytes}-byte limit"
            )))
        }
    }

    /// The record a configuration provider stores.
    pub fn to_record(&self) -> crate::directorates::m::config::StoredRecord {
        crate::directorates::m::config::StoredRecord::from_serde(self).unwrap_or_default()
    }

    /// The Operation actions an Operation's roles may hold: `delegable`, else
    /// [`default_delegable`].
    pub fn delegable_set(&self) -> BTreeSet<String> {
        match &self.delegable {
            Some(list) => list.iter().cloned().collect(),
            None => default_delegable().into_iter().collect(),
        }
    }
}

/// Reads and parses an `access.toml` policy file.
///
/// # Errors
///
/// Returns an error when the file cannot be read, is over `max_bytes` or is not the policy
/// format.
pub fn load_policy(
    path: impl AsRef<Path>,
    max_bytes: Limit,
) -> Result<AccessPolicy, AccessPolicyError> {
    let path = path.as_ref();
    let mut source = String::new();
    let most = max_bytes
        .get()
        .map_or(u64::MAX, |bytes| bytes.saturating_add(1));
    std::fs::File::open(path)
        .and_then(|file| file.take(most).read_to_string(&mut source))
        .map_err(|error| {
            AccessPolicyError(format!(
                "{}: could not read access policy: {error}",
                path.display()
            ))
        })?;
    AccessPolicy::from_toml(&source, max_bytes)
        .map_err(|error| AccessPolicyError(format!("{}: {error}", path.display())))
}

/// The policy a first start writes: the roles `controller`, `operator` and `auditor`, no
/// rules, no chief and the default cap. They are ordinary data, editable and deletable, and
/// are never written again once the record exists. A verdict on a Mission's outcome is theirs who
/// check the work, not theirs who run it: `mission.verify` is on `controller` and `auditor`.
pub fn seeded_policy() -> AccessPolicy {
    const READ: [&str; 11] = [
        "config.read",
        "mission.read",
        "mission.status",
        "product.read",
        "run.read",
        "agent.read",
        "roster.read",
        "station.read",
        "pool.read",
        "cable.read",
        "compartment.read",
    ];
    const CHARGE: [&str; 3] = ["audit.read", "access.read", "run.context"];
    const VERIFY: [&str; 1] = ["mission.verify"];
    const ASSISTANT: [&str; 1] = ["assistant.own_agent"];
    const WORK: [&str; 9] = [
        "mission.create",
        "mission.control",
        "run.input",
        "cable.send",
        "approval.decide",
        "issue.link",
        "issue.comment",
        "issue.update",
        "issue.create",
    ];
    const ADMINISTER: [&str; 15] = [
        "mission.delete",
        "run.delete",
        "config.manage",
        "memory.write",
        "mission.review",
        "compartment.manage",
        "compartment.cover",
        "roster.manage",
        "agent.configure",
        "station.configure",
        "station.enroll",
        "pool.manage",
        "approval.class",
        "access.manage",
        "account.manage",
    ];
    let role = |description: &str, parts: &[&[&str]]| {
        let mut actions: Vec<String> = parts
            .iter()
            .flat_map(|part| part.iter())
            .map(|action| (*action).to_owned())
            .collect();
        actions.sort();
        RoleDef {
            actions,
            description: Some(description.to_owned()),
        }
    };
    let mut policy = AccessPolicy::default();
    policy.roles.insert(
        "controller".into(),
        role(
            "Administers: everything an operator does, plus roster, Agents, Stations, pools, green-ink classes, access and accounts",
            &[&READ, &CHARGE, &VERIFY, &WORK, &ADMINISTER, &ASSISTANT],
        ),
    );
    policy.roles.insert(
        "operator".into(),
        role(
            "A regular user: reads and runs work",
            &[&READ, &WORK, &ASSISTANT],
        ),
    );
    policy.roles.insert(
        "auditor".into(),
        role(
            "Views everything and gives verdicts on Missions' outcomes; changes nothing else",
            &[&READ, &CHARGE, &VERIFY, &ASSISTANT],
        ),
    );
    policy
}
