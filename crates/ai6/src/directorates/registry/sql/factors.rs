//! Factor documents in SQL: one row per family and key, each holding its text.

use std::io;

use super::SqlRegistry;
use crate::directorates::registry::factors::{
    FactorChange, FactorChanges, FactorEdit, FactorKeep, FactorStore, validate_factor_key,
};
use crate::directorates::registry::store::{invalid_data, validate_registry_key};

impl FactorStore for SqlRegistry {
    fn factor_get(&self, family: &str, key: &str) -> io::Result<Option<String>> {
        validate_registry_key(family)?;
        validate_factor_key(key)?;
        // One statement with no transaction around it: a lone read is one round trip.
        self.read_one(
            "SELECT text FROM ai6_factors WHERE family = $1 AND doc_key = $2",
            &[family.into(), key.into()],
        )?
        .into_iter()
        .next()
        .map(|row| row.text(0))
        .transpose()
    }

    fn factor_changes(&self, family: &str, after: u64) -> io::Result<FactorChanges> {
        validate_registry_key(family)?;
        let from = i64::try_from(after).map_err(|_| invalid_data("a revision out of range"))?;
        let rows = self.read_one(
            "SELECT doc_key, text, revision FROM ai6_factors              WHERE family = $1 AND revision > $2 ORDER BY revision",
            &[family.into(), from.into()],
        )?;
        let mut cursor = after;
        let mut documents = Vec::with_capacity(rows.len());
        for row in rows {
            cursor = cursor.max(u64::try_from(row.int(2)?).unwrap_or(0));
            documents.push((row.text(0)?, row.text(1)?));
        }
        Ok(FactorChanges {
            documents,
            cursor,
            complete: after == 0,
        })
    }

    fn factor_documents(&self, family: &str) -> io::Result<Vec<(String, String)>> {
        validate_registry_key(family)?;
        let rows = self.read(|tx| {
            tx.query(
                "SELECT doc_key, text FROM ai6_factors WHERE family = $1 ORDER BY doc_key",
                &[family.into()],
            )
        })?;
        rows.into_iter()
            .map(|row| Ok((row.text(0)?, row.text(1)?)))
            .collect()
    }

    fn factor_update(&self, family: &str, key: &str, edit: &mut FactorEdit<'_>) -> io::Result<()> {
        validate_registry_key(family)?;
        validate_factor_key(key)?;
        self.write(|tx, revision| {
            let held = tx
                .query_opt(
                    "SELECT text FROM ai6_factors WHERE family = $1 AND doc_key = $2",
                    &[family.into(), key.into()],
                )?
                .map(|row| row.text(0))
                .transpose()?;
            match edit(held.as_deref())? {
                FactorChange::Keep => Ok(()),
                FactorChange::Put(text) => {
                    if !self.current_limits().tokens.record_bytes.allows(text.len()) {
                        return Err(invalid_data("a factor document exceeds the size limit"));
                    }
                    tx.execute(
                        "INSERT INTO ai6_factors (family, doc_key, text, revision) \
                         VALUES ($1, $2, $3, $4) ON CONFLICT (family, doc_key) \
                         DO UPDATE SET text = excluded.text, revision = excluded.revision",
                        &[family.into(), key.into(), text.into(), revision.into()],
                    )?;
                    Ok(())
                }
                FactorChange::Remove => {
                    tx.execute(
                        "DELETE FROM ai6_factors WHERE family = $1 AND doc_key = $2",
                        &[family.into(), key.into()],
                    )?;
                    Ok(())
                }
            }
        })
    }

    fn factor_retain(&self, family: &str, keep: &mut FactorKeep<'_>) -> io::Result<usize> {
        validate_registry_key(family)?;
        self.write(|tx, _| {
            let rows = tx.query(
                "SELECT doc_key, text FROM ai6_factors WHERE family = $1",
                &[family.into()],
            )?;
            let mut removed = 0;
            for row in rows {
                let (key, text) = (row.text(0)?, row.text(1)?);
                if !keep(&key, &text) {
                    tx.execute(
                        "DELETE FROM ai6_factors WHERE family = $1 AND doc_key = $2",
                        &[family.into(), key.as_str().into()],
                    )?;
                    removed += 1;
                }
            }
            Ok(removed)
        })
    }
}
