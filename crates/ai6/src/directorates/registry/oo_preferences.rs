//! Personal Outer Office preferences, keyed by the directory's person ID.

use std::{fs, io, path::PathBuf};

use serde_json::Value;

use crate::bootstrap::oo::OoSettings;

use super::principals::PrincipalRecord;
use super::store::{FileRegistry, invalid_data};

/// A validated `[oo]` definition. The JSON keeps the keys the person actually set, so newly
/// added settings can still take their defaults.
#[derive(Debug, Clone, PartialEq)]
pub struct OoPreferences(Value);

impl OoPreferences {
    /// Reads the personal settings as a JSON object.
    ///
    /// # Errors
    ///
    /// Refuses invalid settings and `[oo.assets]`, which selects the web engine and fonts
    /// before the browser establishes the person's identity.
    pub fn from_json(definition: Value) -> Result<Self, String> {
        if !definition.is_object() {
            return Err("Outer Office settings must be an object".to_owned());
        }
        if definition.get("assets").is_some() {
            return Err("oo.assets is set by the deployment before sign-in".to_owned());
        }
        OoSettings::from_json(&definition)?;
        Ok(Self(definition))
    }

    /// The validated definition as written.
    pub fn into_json(self) -> Value {
        self.0
    }

    pub(super) fn text(&self) -> String {
        self.0.to_string()
    }

    pub(super) fn read(text: &str) -> io::Result<Self> {
        let json = serde_json::from_str(text).map_err(|error| invalid_data(error.to_string()))?;
        Self::from_json(json).map_err(invalid_data)
    }
}

/// The preferences a person has saved for Outer Office.
pub trait OoPreferenceStore {
    /// Reads `person`'s preferences, if they have a record.
    ///
    /// # Errors
    ///
    /// I/O errors or an invalid stored record.
    fn oo_preferences(&self, person: &str) -> io::Result<Option<OoPreferences>>;

    /// Atomically replaces `person`'s preferences.
    ///
    /// # Errors
    ///
    /// I/O errors.
    fn put_oo_preferences(&self, person: &str, preferences: &OoPreferences) -> io::Result<()>;
}

impl FileRegistry {
    fn oo_preferences_path(&self, person: &str) -> PathBuf {
        self.root
            .join("oo-preferences")
            .join(format!("{}.json", PrincipalRecord::key(person)))
    }
}

impl OoPreferenceStore for FileRegistry {
    fn oo_preferences(&self, person: &str) -> io::Result<Option<OoPreferences>> {
        match fs::read_to_string(self.oo_preferences_path(person)) {
            Ok(text) => OoPreferences::read(&text).map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn put_oo_preferences(&self, person: &str, preferences: &OoPreferences) -> io::Result<()> {
        let _lock = self.lock()?;
        self.write_atomic(
            &self.oo_preferences_path(person),
            preferences.text().as_bytes(),
        )
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::directorates::registry::suite::{Store, backend_tests};

    fn oo_preferences_survive_reopen_and_stay_with_their_person(store: &dyn Store) {
        let old = store.handle();
        old.note_principal(&crate::PrincipalRecord::new("other", "Other", 1.0))
            .unwrap();
        assert!(old.oo_preferences("directory/person").unwrap().is_none());
        let first = OoPreferences::from_json(json!({"appearance": {"theme": "light"}})).unwrap();
        old.put_oo_preferences("directory/person", &first).unwrap();
        let again = store.handle();
        assert_eq!(
            again.oo_preferences("directory/person").unwrap(),
            Some(first)
        );
        assert!(again.oo_preferences("other").unwrap().is_none());
        assert_eq!(again.principal("other").unwrap().unwrap().name, "Other");
        let second = OoPreferences::from_json(json!({"pages": {"audit": 30}})).unwrap();
        again
            .put_oo_preferences("directory/person", &second)
            .unwrap();
        assert_eq!(
            old.oo_preferences("directory/person").unwrap(),
            Some(second)
        );
        assert!(old.oo_preferences("other").unwrap().is_none());
    }

    backend_tests!(oo_preferences_survive_reopen_and_stay_with_their_person);

    #[test]
    fn preferences_keep_their_keys_in_the_order_written_and_refuse_as_recorded() {
        let mut text = String::new();
        for document in [
            r#"{}"#,
            r#"{"appearance":{"theme":"dusk"},"chat":{"width":500.0,"min_width":300}}"#,
            r#"{"refresh":{"audit":30},"appearance":{"theme":"light"}}"#,
            r#"{"appearance":{"theme":"light"},"appearance":{"theme":"dusk"}}"#,
            r#"{"chat":{"width":4e2,"max_width":1000,"min_width":1}}"#,
        ] {
            let value: serde_json::Value = serde_json::from_str(document).unwrap();
            let kept = OoPreferences::from_json(value);
            let line = match kept {
                Ok(kept) => {
                    let stored = kept.text();
                    let again = OoPreferences::read(&stored).unwrap();
                    assert_eq!(again, kept);
                    format!(
                        "{stored} -> {}",
                        serde_json::to_string(&again.into_json()).unwrap()
                    )
                }
                Err(error) => format!("refused: {error}"),
            };
            text.push_str(&format!("{document}\n  {line}\n"));
        }
        for document in [
            r#"[]"#,
            r#"null"#,
            r#"{"assets":{}}"#,
            r#"{"assets":null}"#,
            r#"{"appearance":{"theme":"nope"}}"#,
            r#"{"unknown":1}"#,
            r#"{"chat":{"width":1,"min_width":5}}"#,
        ] {
            let value: serde_json::Value = serde_json::from_str(document).unwrap();
            text.push_str(&format!(
                "{document}\n  {:?}\n",
                OoPreferences::from_json(value).map(|kept| kept.text())
            ));
        }
        for stored in ["", "[]", "not json", r#"{"assets":1}"#] {
            text.push_str(&format!(
                "read {stored:?}\n  {:?}\n",
                OoPreferences::read(stored)
                    .map(|kept| kept.text())
                    .map_err(|error| error.to_string())
            ));
        }
        crate::golden::check("oo_preferences_documents.txt", &text);
    }
}
