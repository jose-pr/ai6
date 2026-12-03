//! The credentials in a `unex` record's provider configurations, as the record is shown and
//! written back. Which fields hold one is the record's `secret_fields`; a reference shows as it is,
//! a literal as `<redacted>`, and `<redacted>` sent back keeps the stored literal
//! ([`ai6::directorates::m::provider_secrets`]).

use std::collections::BTreeMap;

use ai6::StoredRecord;
use ai6::directorates::m::provider_secrets::SecretBearing;
use ai6::guatiao::{List, Map, TryAsMut, TryAsRef, Value};

/// The provider configurations of a `unex` definition: the four `*_config` objects, each
/// authenticator's `config` and the sign-in policy's.
fn configs(definition: &mut Value) -> Vec<(String, &mut Map)> {
    let Some(record) = TryAsMut::<Map>::try_as_mut(definition) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for (name, value) in record.iter_mut() {
        match &**name {
            "directory_config"
            | "authorizer_config"
            | "accounts_config"
            | "page_authenticator_config" => {
                if let Some(config) = TryAsMut::<Map>::try_as_mut(value) {
                    found.push((name.to_string(), config));
                }
            }
            "authenticators" => {
                if let Some(entries) = TryAsMut::<List>::try_as_mut(value) {
                    for (index, entry) in entries.iter_mut().enumerate() {
                        if let Some(config) = TryAsMut::<Map>::try_as_mut(entry)
                            .and_then(|entry| entry.get_mut("config"))
                            .and_then(TryAsMut::<Map>::try_as_mut)
                        {
                            found.push((format!("authenticators[{index}]"), config));
                        }
                    }
                }
            }
            "sign_in_policy" => {
                if let Some(config) = TryAsMut::<Map>::try_as_mut(value)
                    .and_then(|policy| policy.get_mut("config"))
                    .and_then(TryAsMut::<Map>::try_as_mut)
                {
                    found.push(("sign_in_policy".to_owned(), config));
                }
            }
            _ => {}
        }
    }
    found
}

fn listed(definition: &StoredRecord) -> Vec<String> {
    definition
        .get("secret_fields")
        .and_then(TryAsRef::<List>::try_as_ref)
        .map(|names| {
            names
                .iter()
                .filter_map(|name| TryAsRef::<str>::try_as_ref(name).map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// `definition` as it is shown: every secret-bearing literal is `<redacted>`.
pub(crate) fn redact_unex(definition: &mut StoredRecord) {
    let listed = listed(definition);
    let bearing = SecretBearing {
        schema: None,
        listed: &listed,
    };
    for (_, config) in configs(definition.value_mut()) {
        bearing.redact(config);
    }
}

/// Puts the literals `stored` holds back where `definition` sends `<redacted>`.
pub(crate) fn keep_redacted_unex(definition: &mut StoredRecord, stored: &StoredRecord) {
    let names = {
        let mut names = listed(definition);
        names.extend(listed(stored));
        names
    };
    let bearing = SecretBearing {
        schema: None,
        listed: &names,
    };
    let mut stored = stored.clone();
    let held: BTreeMap<String, Map> = configs(stored.value_mut())
        .into_iter()
        .map(|(label, config)| (label, config.clone()))
        .collect();
    for (label, config) in configs(definition.value_mut()) {
        if let Some(held) = held.get(&label) {
            bearing.keep_redacted(config, held);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const PLANTED: &str = "hunter2-planted";

    fn record() -> StoredRecord {
        crate::rec(json!({
            "directory": "ldap",
            "secret_fields": ["bind_password"],
            "directory_config": {"url": "ldaps://dc", "bind_password": PLANTED},
            "authorizer_config": {"bind_password": {"provider": "file", "key": "ldap-bind"}},
            "authenticators": [{"provider": "ldap", "config": {"bind_password": PLANTED}}],
        }))
    }

    fn as_json(record: &StoredRecord) -> serde_json::Value {
        serde_json::to_value(record).unwrap()
    }

    #[test]
    fn a_shown_record_holds_no_credential_and_keeps_its_references() {
        let mut shown = record();
        redact_unex(&mut shown);
        let shown = as_json(&shown);
        assert!(!shown.to_string().contains(PLANTED), "{shown}");
        assert_eq!(shown["directory_config"]["bind_password"], "<redacted>");
        assert_eq!(shown["directory_config"]["url"], "ldaps://dc");
        assert_eq!(
            shown["authorizer_config"]["bind_password"],
            as_json(&record())["authorizer_config"]["bind_password"]
        );
        assert_eq!(
            shown["authenticators"][0]["config"]["bind_password"],
            "<redacted>"
        );
    }

    #[test]
    fn a_record_shown_and_written_back_keeps_what_it_stored() {
        let mut sent = record();
        redact_unex(&mut sent);
        let mut edited = as_json(&sent);
        edited["directory_config"]["url"] = json!("ldaps://other");
        let mut sent = crate::rec(edited);
        keep_redacted_unex(&mut sent, &record());
        let sent = as_json(&sent);
        assert_eq!(sent["directory_config"]["bind_password"], PLANTED);
        assert_eq!(sent["directory_config"]["url"], "ldaps://other");
        assert_eq!(
            sent["authenticators"][0]["config"]["bind_password"],
            PLANTED
        );
        // A name no one listed is shown as written: nothing is assumed.
        let mut unlisted = as_json(&record());
        unlisted.as_object_mut().unwrap().remove("secret_fields");
        let mut unlisted = crate::rec(unlisted);
        redact_unex(&mut unlisted);
        assert_eq!(
            as_json(&unlisted)["directory_config"]["bind_password"],
            PLANTED
        );
    }
}
