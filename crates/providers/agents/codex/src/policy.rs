//! The effective permission policy Codex returns in `config/read` and thread replies.

use std::collections::BTreeMap;
use std::marker::PhantomData;

use ai6::directorates::section_00::assistant::SCRIPT_ENVIRONMENT;
use ai6::wire::OpaqueJson;
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

use crate::appserver::{JsonObject, Lenient};

/// A checked field, retaining a malformed member so the refusal can quote what Codex said.
#[derive(Default, Deserialize)]
#[serde(untagged)]
enum Field<T> {
    Known(T),
    Malformed(OpaqueJson),
    #[default]
    #[serde(skip_deserializing)]
    Missing,
}

impl<T> Field<T> {
    fn known(&self) -> Option<&T> {
        match self {
            Self::Known(value) => Some(value),
            _ => None,
        }
    }

    fn is_missing_or_null(&self) -> bool {
        matches!(self, Self::Missing) || matches!(self, Self::Malformed(value) if value.is_null())
    }
}

impl<T: Serialize> Field<T> {
    fn shown(&self) -> String {
        match self {
            Self::Known(value) => json(value),
            Self::Malformed(value) => json(value),
            Self::Missing => "missing".to_owned(),
        }
    }
}

fn json(value: &impl Serialize) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// Object entries in the order Codex supplied them, which is also the order used in refusals.
struct Fields<T>(Vec<(String, T)>);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Fields<T> {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct Members<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for Members<T> {
            type Value = Fields<T>;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a Codex configuration table")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Fields<T>, A::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry()? {
                    entries.push(entry);
                }
                Ok(Fields(entries))
            }
        }
        input.deserialize_map(Members(PhantomData))
    }
}

trait CheckedKey {
    const KEY: &'static str;
}

/// The table member AI6 interprets and the remaining settings Codex owns. Keep the member's
/// position among the extras so a refusal lists surprising settings in their original order.
struct PolicyTable<T> {
    known: Option<(usize, Field<T>)>,
    extras: Fields<OpaqueJson>,
}

impl<'de, T: CheckedKey + serde::de::DeserializeOwned> Deserialize<'de> for PolicyTable<T> {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        let mut extras = Fields::deserialize(input)?;
        let known = extras
            .0
            .iter()
            .position(|(key, _)| key == T::KEY)
            .map(|index| {
                let payload: OpaqueJson = extras.0.remove(index).1;
                let field = payload
                    .clone()
                    .decode()
                    .map_or_else(|_| Field::Malformed(payload), Field::Known);
                (index, field)
            });
        Ok(Self { known, extras })
    }
}

impl<T> PolicyTable<T> {
    fn changes(&self, prefix: &str, checked: impl FnOnce(&Field<T>) -> Vec<String>) -> Vec<String> {
        let extras = |fields: &[(String, OpaqueJson)]| {
            fields
                .iter()
                .filter(|(_, value)| !value.is_null())
                .map(|(key, value)| format!("{prefix}.{key} is {}", json(value)))
                .collect::<Vec<_>>()
        };
        match &self.known {
            Some((index, field)) => {
                let (before, after) = self.extras.0.split_at(*index);
                let mut found = extras(before);
                found.extend(checked(field));
                found.extend(extras(after));
                found
            }
            None => extras(&self.extras.0),
        }
    }
}

#[derive(Deserialize)]
#[serde(transparent)]
struct Filesystem(Fields<Field<String>>);

impl CheckedKey for Filesystem {
    const KEY: &'static str = "filesystem";
}

impl Filesystem {
    fn changes(&self, prefix: &str, rules: &[(String, &str)]) -> Vec<String> {
        let expected: BTreeMap<_, _> = rules
            .iter()
            .map(|(key, access)| (key.as_str(), *access))
            .collect();
        let actual = &self.0.0;
        let mut found: Vec<_> = actual
            .iter()
            .filter(|(key, field)| {
                !field.is_missing_or_null()
                    && field.known().map(String::as_str) != expected.get(key.as_str()).copied()
            })
            .map(|(key, field)| format!("{prefix} has {key:?} = {}", field.shown()))
            .collect();
        found.extend(
            expected
                .keys()
                .filter(|key| {
                    actual
                        .iter()
                        .find(|(name, _)| name == **key)
                        .is_none_or(|(_, field)| field.is_missing_or_null())
                })
                .map(|key| format!("{prefix} lacks {key:?}")),
        );
        found
    }
}

#[derive(Deserialize, Serialize)]
#[serde(transparent)]
struct IncludeOnly(Vec<String>);

impl CheckedKey for IncludeOnly {
    const KEY: &'static str = "include_only";
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct ConfigRead {
    config: Lenient<JsonObject<Config>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Config {
    default_permissions: Field<String>,
    permissions: Lenient<BTreeMap<String, Lenient<PolicyTable<Filesystem>>>>,
    shell_environment_policy: Lenient<PolicyTable<IncludeOnly>>,
}

impl ConfigRead {
    pub(crate) fn profile_changes(&self, name: &str, rules: &[(String, &str)]) -> Vec<String> {
        let absent = Config::default();
        let config = self.config.read().map_or(&absent, |object| &object.0);
        let mut found = Vec::new();
        if config.default_permissions.known().map(String::as_str) != Some(name) {
            found.push(format!(
                "default_permissions is {}",
                config.default_permissions.shown()
            ));
        }
        let prefix = format!("permissions.{name}");
        let profile = config
            .permissions
            .read()
            .and_then(|profiles| profiles.get(name))
            .and_then(Lenient::read);
        if let Some(profile) = profile {
            found.extend(profile.changes(&prefix, |field| {
                let prefix = format!("{prefix}.filesystem");
                match field {
                    Field::Known(filesystem) => filesystem.changes(&prefix, rules),
                    Field::Malformed(held) => vec![format!("{prefix} is {}", json(held))],
                    Field::Missing => Vec::new(),
                }
            }));
        } else {
            found.push(format!("{prefix} is missing"));
        }
        found
    }

    pub(crate) fn environment_changes(&self) -> Vec<String> {
        let prefix = "shell_environment_policy";
        let policy = self
            .config
            .read()
            .and_then(|config| config.0.shell_environment_policy.read());
        let Some(policy) = policy else {
            return vec![format!("{prefix} is missing")];
        };
        policy.changes(prefix, |include| {
            if include
                .known()
                .is_some_and(|names| names.0 == SCRIPT_ENVIRONMENT)
            {
                Vec::new()
            } else {
                vec![format!("{prefix}.include_only is {}", include.shown())]
            }
        })
    }
}

/// The reported permission profile and network access of a new or resumed Codex thread.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct ThreadPermissions {
    active_permission_profile: Lenient<JsonObject<ActiveProfile>>,
    sandbox: Lenient<JsonObject<Sandbox>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ActiveProfile {
    id: Field<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Sandbox {
    network_access: Lenient<bool>,
}

impl ThreadPermissions {
    pub(crate) fn changes(&self, name: &str) -> Vec<String> {
        let id = self
            .active_permission_profile
            .read()
            .map_or(&Field::Missing, |profile| &profile.0.id);
        let mut found = Vec::new();
        if id.known().map(String::as_str) != Some(name) {
            found.push(format!("the thread's permission profile is {}", id.shown()));
        }
        let network = self
            .sandbox
            .read()
            .and_then(|sandbox| sandbox.0.network_access.copied());
        if network == Some(true) {
            found.push("the thread's sandbox has network access".to_owned());
        }
        found
    }
}
