//! Personal Outer Office preferences in SQL.

use std::io;

use super::SqlRegistry;
use crate::directorates::registry::oo_preferences::{OoPreferenceStore, OoPreferences};

impl OoPreferenceStore for SqlRegistry {
    fn oo_preferences(&self, person: &str) -> io::Result<Option<OoPreferences>> {
        self.read(|tx| {
            tx.query_opt(
                "SELECT record FROM ai6_oo_preferences WHERE person = $1",
                &[person.into()],
            )?
            .map(|row| OoPreferences::read(&row.text(0)?))
            .transpose()
        })
    }

    fn put_oo_preferences(&self, person: &str, preferences: &OoPreferences) -> io::Result<()> {
        let text = preferences.text();
        self.write(|tx, revision| {
            tx.execute(
                "INSERT INTO ai6_oo_preferences (person, record, revision) VALUES ($1, $2, $3) \
                 ON CONFLICT (person) DO UPDATE SET record = excluded.record, \
                 revision = excluded.revision",
                &[person.into(), text.into(), revision.into()],
            )?;
            Ok(())
        })
    }
}
