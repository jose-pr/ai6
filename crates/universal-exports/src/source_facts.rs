//! What the Stations publish of each Operation's Source instances at check-in.
//!
//! The gateway loads no Source provider, so a Station, which does, publishes each instance's web
//! page, project and intake labels under `source_facts` (never a credential). The gateway takes an
//! instance's facts from the newest check-in of a Station that serves its Operation; a Station
//! that does not serve it is not believed, and a check-in with no `source_facts` says nothing.

use std::sync::Arc;
use std::time::Duration;

use ai6::{RegistryBackend, SourceFacts, StationRecord, published_sources};

use crate::SourceFactsFn;

/// The hook that reads Source facts from the Stations' latest check-ins in `registry`.
pub fn published_source_facts(registry: Arc<dyn RegistryBackend>) -> SourceFactsFn {
    Arc::new(move |operation, instance, _provider, _settings| {
        let records = registry.stations(Duration::MAX).ok()?;
        newest(&records, operation, instance)
    })
}

/// Whether the check-in lists `operation` as one its Station has a checkout of or may place
/// Missions of.
fn serves(record: &StationRecord, operation: &str) -> bool {
    ["operations", "runnable_operations"]
        .into_iter()
        .any(|key| {
            record
                .info()
                .get(key)
                .and_then(serde_json::Value::as_array)
                .is_some_and(|listed| listed.iter().any(|id| id.as_str() == Some(operation)))
        })
}

/// What the newest check-in of a Station serving `operation` says of its `instance`.
fn newest(records: &[StationRecord], operation: &str, instance: &str) -> Option<SourceFacts> {
    records
        .iter()
        .filter(|record| serves(record, operation))
        .filter_map(|record| {
            let mut sources = published_sources(record.info());
            let published = sources.remove(operation)?.remove(instance)?;
            Some((record.seen(), published.facts()))
        })
        .max_by(|left, right| left.0.total_cmp(&right.0))
        .map(|(_, facts)| facts)
}
