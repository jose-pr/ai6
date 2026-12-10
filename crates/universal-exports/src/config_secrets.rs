//! The credentials in a `unex` record's provider configurations, as the record is shown and
//! written back. Which fields hold one is the record's `secret_fields`; a reference shows as it is,
//! a literal as `<redacted>`, and `<redacted>` sent back keeps the stored literal
//! ([`ai6::directorates::m::provider_secrets`]).

use std::collections::BTreeMap;

use ai6::StoredRecord;
use ai6::directorates::m::provider_secrets::{REDACTED, SecretBearing};
use ai6::guatiao::{List, Map, TryAsMut, TryAsRef, Value};

/// Each account of a pool record that holds `settings`, with the provider and kind it names.
fn pool_settings(definition: &mut StoredRecord) -> Vec<(Option<String>, String, &mut Map)> {
    let Some(accounts) = TryAsMut::<Map>::try_as_mut(definition.value_mut())
        .and_then(|record| record.get_mut("account"))
        .and_then(TryAsMut::<Map>::try_as_mut)
    else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for (_, account) in accounts.iter_mut() {
        let Some(account) = TryAsMut::<Map>::try_as_mut(account) else {
            continue;
        };
        let text = |key: &str| {
            account
                .get(key)
                .and_then(TryAsRef::<str>::try_as_ref)
                .map(str::to_owned)
        };
        let (provider, kind) = (text("provider"), text("kind").unwrap_or_default());
        if let Some(settings) = account
            .get_mut("settings")
            .and_then(TryAsMut::<Map>::try_as_mut)
        {
            found.push((provider, kind, settings));
        }
    }
    found
}

/// The names of the settings that hold a text: all a kind no host reports could mean as a credential.
fn text_keys(settings: &Map) -> Vec<String> {
    settings
        .iter()
        .filter(|entry| TryAsRef::<str>::try_as_ref(entry.value()).is_some())
        .map(|entry| entry.key().to_owned())
        .collect()
}

/// `definition`, a pool record, as it is shown: every credential an account's settings hold as a value is
/// `<redacted>`. A credential is a setting its kind's schema marks `x-sensitive`, as `reports` give the kind; for a
/// kind no host reports, and a pool that lets credentials be written in its record, every text is taken for one.
pub(crate) fn redact_pool(definition: &mut StoredRecord, reports: &ai6::providers::Reports) {
    for (provider, kind, settings) in pool_settings(definition) {
        let schema = ai6::providers::account_kind_schema(provider.as_deref(), &kind, reports);
        let listed = if schema.is_some() {
            Vec::new()
        } else {
            text_keys(settings)
        };
        SecretBearing {
            schema: schema.as_ref(),
            listed: &listed,
        }
        .redact(settings);
    }
}

/// Puts the text `stored`, a pool record, holds back wherever `definition` sends `<redacted>` in an account's
/// settings: whichever setting it was, since what a read showed as `<redacted>` was a text of the record.
pub(crate) fn keep_redacted_pool(definition: &mut StoredRecord, stored: &StoredRecord) {
    let held: BTreeMap<String, Map> = TryAsRef::<Map>::try_as_ref(stored.value())
        .and_then(|record| record.get("account"))
        .and_then(TryAsRef::<Map>::try_as_ref)
        .into_iter()
        .flat_map(|accounts| accounts.iter())
        .filter_map(|entry| {
            let settings = TryAsRef::<Map>::try_as_ref(entry.value())?
                .get("settings")
                .and_then(TryAsRef::<Map>::try_as_ref)?;
            Some((entry.key().to_owned(), settings.clone()))
        })
        .collect();
    let Some(accounts) = TryAsMut::<Map>::try_as_mut(definition.value_mut())
        .and_then(|record| record.get_mut("account"))
        .and_then(TryAsMut::<Map>::try_as_mut)
    else {
        return;
    };
    for (name, account) in accounts.iter_mut() {
        let Some(held) = held.get(&name.to_string()) else {
            continue;
        };
        let Some(settings) = TryAsMut::<Map>::try_as_mut(account)
            .and_then(|account| account.get_mut("settings"))
            .and_then(TryAsMut::<Map>::try_as_mut)
        else {
            continue;
        };
        for (key, value) in settings.iter_mut() {
            if TryAsRef::<str>::try_as_ref(value) != Some(REDACTED) {
                continue;
            }
            if let Some(text) = held.get(key).and_then(TryAsRef::<str>::try_as_ref) {
                *value = Value::from(text);
            }
        }
    }
}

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

    fn pool_record() -> StoredRecord {
        crate::rec(json!({
            "handler": "claude",
            "allow_inline_credentials": true,
            "account": {
                "keyed": {"provider": "gateway_accounts", "kind": "test-gateway", "settings": {
                    "base_url": "http://gateway.example",
                    "api_key": PLANTED,
                }},
                "named": {"provider": "gateway_accounts", "kind": "test-gateway", "settings": {
                    "api_key": {"secret": "team"},
                }},
                "unreported": {"kind": "elsewhere", "settings": {"token": PLANTED, "count": 3}},
            },
        }))
    }

    fn gateway_reports() -> Vec<(String, Vec<ai6::providers::ProviderEntry>)> {
        let entry: ai6::providers::ProviderEntry = serde_json::from_value(json!({
            "id": "gateway_accounts", "name": "g", "version": "0", "digest": "",
            "kinds": ["account_provider"],
            "account_kinds": [{"id": "test-gateway", "title": "t", "settings": {"properties": {
                "api_key": {"type": "string", "x-sensitive": true},
                "base_url": {"type": "string"}
            }}}]
        }))
        .unwrap();
        vec![("worker".to_owned(), vec![entry])]
    }

    #[test]
    fn a_shown_pool_holds_no_credential_an_account_wrote_in_it() {
        let reports = gateway_reports();
        let mut shown = pool_record();
        redact_pool(&mut shown, &reports);
        let shown = as_json(&shown);
        assert!(!shown.to_string().contains(PLANTED), "{shown}");
        let settings = |account: &str| shown["account"][account]["settings"].clone();
        assert_eq!(settings("keyed")["api_key"], "<redacted>");
        assert_eq!(
            settings("keyed")["base_url"],
            "http://gateway.example",
            "a setting that is no credential is shown"
        );
        assert_eq!(
            settings("named")["api_key"],
            json!({"secret": "team"}),
            "a reference to a named secret shows as it is"
        );
        // A kind no host reports: every text is taken for a credential, and a number is none.
        assert_eq!(settings("unreported")["token"], "<redacted>");
        assert_eq!(settings("unreported")["count"], 3);
    }

    #[test]
    fn a_pool_read_and_written_back_keeps_the_credential_it_held() {
        let reports = gateway_reports();
        let stored = pool_record();
        let mut sent = pool_record();
        redact_pool(&mut sent, &reports);
        keep_redacted_pool(&mut sent, &stored);
        assert_eq!(as_json(&sent), as_json(&stored));
        // Whatever the placeholder stands for is put back, a plain setting a read showed as one included.
        let mut sent = as_json(&stored);
        sent["account"]["keyed"]["settings"]["base_url"] = json!("<redacted>");
        let mut sent = crate::rec(sent);
        keep_redacted_pool(&mut sent, &stored);
        assert_eq!(
            as_json(&sent)["account"]["keyed"]["settings"]["base_url"],
            "http://gateway.example"
        );
        // A new value is written as sent, and a credential the person did not resend is not invented.
        let mut changed = pool_record();
        redact_pool(&mut changed, &reports);
        let mut json = as_json(&changed);
        json["account"]["keyed"]["settings"]["api_key"] = json!("a-new-value");
        let mut changed = crate::rec(json);
        keep_redacted_pool(&mut changed, &stored);
        assert_eq!(
            as_json(&changed)["account"]["keyed"]["settings"]["api_key"],
            "a-new-value"
        );
    }
}
