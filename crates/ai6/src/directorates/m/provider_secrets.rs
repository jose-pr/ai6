// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Credentials inside a provider's configuration (a directory's bind password, an authorizer's
//! token): which fields hold one, what they may hold, and what a read of the record shows.
//!
//! A field is secret-bearing when the provider's own schema marks it `x-sensitive` or the record's
//! `secret_fields` names it; no name is assumed. Such a field holds a **reference**,
//! `{ provider = "file", key = "..." }` or `{ secret = "name" }`, read when the provider is
//! built and used in memory only. A literal there still works and is reported as a weakening.
//! Anything that shows the record shows a reference as it is and a literal as [`REDACTED`], and a
//! write that sends [`REDACTED`] back leaves the stored literal as it was.

use std::collections::BTreeSet;

use guatiao::schema::read::{FieldRef, SchemaRef};
use guatiao::{Map, TryAsMut, TryAsRef, Value};
pub use zeroize::Zeroizing;

use crate::bootstrap::SecretRef;

/// What a secret-bearing literal is shown as.
pub const REDACTED: &str = "<redacted>";

/// Which fields of a provider's configuration hold a credential.
#[derive(Debug, Clone, Copy)]
pub struct SecretBearing<'a> {
    /// The provider's configuration schema, when one is known.
    pub schema: Option<&'a guatiao::Value>,
    /// The record's `secret_fields`.
    pub listed: &'a [String],
}

impl<'a> SecretBearing<'a> {
    /// The fields the provider's schema declares at the top.
    fn declared(&self) -> Vec<FieldRef<'a>> {
        self.schema
            .and_then(SchemaRef::new)
            .map(|schema| schema.fields().collect())
            .unwrap_or_default()
    }

    /// Calls `visit` on each secret-bearing field of `config`, at any depth.
    fn walk<E>(
        &self,
        config: &mut Map,
        declared: &[FieldRef<'_>],
        visit: &mut dyn FnMut(&str, &mut Value) -> Result<(), E>,
    ) -> Result<(), E> {
        for (key, value) in config.iter_mut() {
            let field: &str = key;
            let property = declared.iter().find(|property| property.key() == field);
            let marked = property.is_some_and(FieldRef::is_sensitive);
            if marked || self.listed.iter().any(|name| name == field) {
                visit(field, value)?;
            } else if let Some(inner) = TryAsMut::<Map>::try_as_mut(value) {
                let nested: Vec<FieldRef<'_>> = property
                    .map(|property| property.kind().fields().collect())
                    .unwrap_or_default();
                self.walk(inner, &nested, visit)?;
            }
        }
        Ok(())
    }

    /// `config` with each secret-bearing literal replaced by [`REDACTED`]; a reference stays.
    pub fn redact(&self, config: &mut Map) {
        let shown: Result<(), std::convert::Infallible> =
            self.walk(config, &self.declared(), &mut |_, value| {
                if TryAsRef::<str>::try_as_ref(value).is_some() {
                    *value = Value::from(REDACTED);
                }
                Ok(())
            });
        // Nothing in the visitor can fail.
        let _ = shown;
    }

    /// Where a write sends [`REDACTED`] for a secret-bearing field, puts the literal `stored`
    /// holds there back, so a record read and written back loses nothing.
    pub fn keep_redacted(&self, config: &mut Map, stored: &Map) {
        let mut kept: Vec<(String, Zeroizing<String>)> = Vec::new();
        let mut literals = stored.clone();
        let mut collect = |field: &str, value: &mut Value| -> Result<(), ()> {
            if let Some(text) = TryAsRef::<str>::try_as_ref(value) {
                kept.push((field.to_owned(), Zeroizing::new(text.to_owned())));
            }
            Ok(())
        };
        let _ = self.walk(&mut literals, &self.declared(), &mut collect);
        let mut restore = |field: &str, value: &mut Value| -> Result<(), ()> {
            if TryAsRef::<str>::try_as_ref(value) == Some(REDACTED)
                && let Some((_, literal)) = kept.iter().find(|(name, _)| name == field)
            {
                *value = Value::from(literal.as_str());
            }
            Ok(())
        };
        let _ = self.walk(config, &self.declared(), &mut restore);
    }

    /// Replaces each reference in a secret-bearing field with what `read` gives for it; a literal
    /// stays. The values are in memory only: the caller wipes what it builds from them.
    ///
    /// # Errors
    ///
    /// A field holding an object that is no reference, or what `read` refuses; the text names the
    /// field and never a value.
    pub fn resolve(
        &self,
        config: &mut Map,
        read: &dyn Fn(&SecretRef) -> Result<Zeroizing<String>, String>,
    ) -> Result<(), String> {
        self.walk(config, &self.declared(), &mut |field, value| {
            if TryAsRef::<Map>::try_as_ref(value).is_none() {
                return Ok(());
            }
            let reference: SecretRef = crate::directorates::m::records::from_value(value)
                .map_err(|_| format!("`{field}` is a credential: a secret reference"))?;
            let text = read(&reference).map_err(|why| format!("`{field}`: {why}"))?;
            *value = Value::from(text.as_str());
            Ok(())
        })
    }

    /// The credential fields of `config` written as a literal, by name, for a weakening.
    pub fn literals(&self, config: &Map) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        let mut copy = config.clone();
        let _ = self.walk(
            &mut copy,
            &self.declared(),
            &mut |field, value| -> Result<(), ()> {
                if TryAsRef::<str>::try_as_ref(value).is_some() {
                    found.insert(field.to_owned());
                }
                Ok(())
            },
        );
        found
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const PLANTED: &str = "hunter2-planted";

    fn map_of(value: serde_json::Value) -> Map {
        let value: Value = guatiao_serde::from_serde(value).unwrap();
        TryAsRef::<Map>::try_as_ref(&value).cloned().unwrap()
    }

    fn config() -> Map {
        map_of(json!({
            "url": "ldaps://dc",
            "bind_password": PLANTED,
            "inner": { "token": PLANTED, "name": "x" },
            "ref_password": { "provider": "file", "key": "ldap-bind" },
        }))
    }

    /// The text at a dotted path of `config`.
    fn text<'a>(config: &'a Map, path: &str) -> Option<&'a str> {
        let mut at: &Value = config.get(path.split('.').next()?)?;
        for key in path.split('.').skip(1) {
            at = TryAsRef::<Map>::try_as_ref(at)?.get(key)?;
        }
        TryAsRef::<str>::try_as_ref(at)
    }

    fn listed() -> Vec<String> {
        ["bind_password", "token", "ref_password"]
            .map(str::to_owned)
            .to_vec()
    }

    fn schema() -> guatiao::Value {
        guatiao_serde::from_serde(
            json!({"type": "object", "properties": {"inner": {"type": "object",
                "properties": {"name": {"type": "string", "x-sensitive": true}}}}}),
        )
        .unwrap()
    }

    #[test]
    fn a_literal_is_shown_redacted_and_a_reference_as_it_is_at_any_depth() {
        let list = listed();
        let bearing = SecretBearing {
            schema: None,
            listed: &list,
        };
        let mut shown = config();
        bearing.redact(&mut shown);
        assert_eq!(text(&shown, "bind_password"), Some(REDACTED));
        assert_eq!(text(&shown, "inner.token"), Some(REDACTED));
        assert_eq!(text(&shown, "inner.name"), Some("x"));
        assert_eq!(text(&shown, "url"), Some("ldaps://dc"));
        assert_eq!(shown.get("ref_password"), config().get("ref_password"));
        assert!(!format!("{:?}", Value::from(shown)).contains(PLANTED));
    }

    #[test]
    fn the_schema_marks_fields_with_no_list_and_no_name_is_assumed() {
        let marked = schema();
        let bearing = SecretBearing {
            schema: Some(&marked),
            listed: &[],
        };
        let mut shown = config();
        bearing.redact(&mut shown);
        assert_eq!(text(&shown, "inner.name"), Some(REDACTED));
        // `bind_password` is named by neither: shown as written.
        assert_eq!(text(&shown, "bind_password"), Some(PLANTED));
        assert_eq!(
            bearing.literals(&config()).into_iter().collect::<Vec<_>>(),
            ["name"]
        );
    }

    #[test]
    fn a_redacted_value_written_back_keeps_the_stored_literal() {
        let list = listed();
        let bearing = SecretBearing {
            schema: None,
            listed: &list,
        };
        let mut sent = config();
        bearing.redact(&mut sent);
        sent.set("url", "ldaps://other");
        bearing.keep_redacted(&mut sent, &config());
        assert_eq!(text(&sent, "bind_password"), Some(PLANTED));
        assert_eq!(text(&sent, "inner.token"), Some(PLANTED));
        assert_eq!(text(&sent, "url"), Some("ldaps://other"));
        // A new literal replaces the old; a reference replaces a literal.
        let mut changed = config();
        changed.set("bind_password", "new-one");
        bearing.keep_redacted(&mut changed, &config());
        assert_eq!(text(&changed, "bind_password"), Some("new-one"));
    }

    #[test]
    fn a_reference_is_read_into_memory_and_a_bad_one_is_refused_naming_the_field() {
        let list = listed();
        let bearing = SecretBearing {
            schema: None,
            listed: &list,
        };
        let mut built = config();
        built.set(
            "bind_password",
            map_of(json!({ "provider": "file", "key": "ldap-bind" })),
        );
        let read = |reference: &SecretRef| -> Result<Zeroizing<String>, String> {
            match reference {
                SecretRef::Provider(source) if source.key == "ldap-bind" => {
                    Ok(Zeroizing::new("from-the-file".to_owned()))
                }
                _ => Err("not found".to_owned()),
            }
        };
        bearing.resolve(&mut built, &read).unwrap();
        assert_eq!(text(&built, "bind_password"), Some("from-the-file"));
        assert_eq!(text(&built, "ref_password"), Some("from-the-file"));
        // The literal in `inner.token` stays as written.
        assert_eq!(text(&built, "inner.token"), Some(PLANTED));

        let mut bad = config();
        bad.set("bind_password", map_of(json!({ "nonsense": 1 })));
        let refused = bearing.resolve(&mut bad, &read).unwrap_err();
        assert!(refused.contains("bind_password"), "{refused}");
        let mut missing = config();
        missing.set(
            "bind_password",
            map_of(json!({ "provider": "file", "key": "other" })),
        );
        let refused = bearing.resolve(&mut missing, &read).unwrap_err();
        assert!(
            refused.contains("bind_password") && !refused.contains(PLANTED),
            "{refused}"
        );
    }

    #[test]
    fn literals_are_named_for_a_weakening_and_never_shown() {
        let list = listed();
        let bearing = SecretBearing {
            schema: None,
            listed: &list,
        };
        let found = bearing.literals(&config());
        assert_eq!(
            found.into_iter().collect::<Vec<_>>(),
            ["bind_password", "token"]
        );
    }
}
