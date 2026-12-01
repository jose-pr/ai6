//! Trial suites stored by Operation and suite ID.

use std::io;

use super::SqlRegistry;
use crate::directorates::registry::store::validate_registry_key;
use crate::directorates::registry::trials::{TrialStore, TrialSuite};

impl TrialStore for SqlRegistry {
    fn put_trial_suite(&self, operation: &str, suite: &TrialSuite) -> io::Result<()> {
        validate_registry_key(operation)?;
        suite.validate()?;
        let record = serde_json::to_string(suite).map_err(io::Error::other)?;
        self.write(|tx, _| {
            let inserted = tx.execute(
                "INSERT INTO ai6_trial_suites (operation, id, record) VALUES ($1, $2, $3) \
                 ON CONFLICT (operation, id) DO NOTHING",
                &[
                    operation.into(),
                    suite.id.as_str().into(),
                    record.as_str().into(),
                ],
            )?;
            if inserted == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "trial suite already exists",
                ));
            }
            Ok(())
        })
    }

    fn trial_suite(&self, operation: &str, id: &str) -> io::Result<Option<TrialSuite>> {
        validate_registry_key(operation)?;
        validate_registry_key(id)?;
        self.read(|tx| {
            tx.query_opt(
                "SELECT record FROM ai6_trial_suites WHERE operation = $1 AND id = $2",
                &[operation.into(), id.into()],
            )?
            .map(|row| serde_json::from_str(&row.text(0)?).map_err(io::Error::other))
            .transpose()
        })
    }

    fn trial_suites(&self, operation: &str) -> io::Result<Vec<TrialSuite>> {
        validate_registry_key(operation)?;
        self.read(|tx| {
            tx.query(
                "SELECT record FROM ai6_trial_suites WHERE operation = $1 ORDER BY id",
                &[operation.into()],
            )?
            .into_iter()
            .map(|row| serde_json::from_str(&row.text(0)?).map_err(io::Error::other))
            .collect()
        })
    }
}
