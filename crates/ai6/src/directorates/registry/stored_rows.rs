//! Rows the Registry stored before a brief's data, a lease's metadata and a filed outcome were
//! typed. Each reads on every backend and writes back byte for byte: the formats stay version 1.
//!
//! The texts below are what the Registry wrote for the same values when they were maps of JSON
//! values: the file Registry's indented files and the SQL Registry's compact columns.

use crate::bounds::Limit;
use crate::directorates::registry::brief_data::LeaseMeta;
use crate::directorates::registry::outcome::MissionOutcome;
use crate::directorates::registry::products::mission_product;
use crate::directorates::registry::store::{Brief, DEFAULT_LEASE};
use crate::directorates::registry::suite::{Store, backend_tests};

include!("stored_rows_fixtures.rs");

fn brief_of(text: &str, name: &str) -> Brief {
    let mut brief: Brief = serde_json::from_str(text).unwrap();
    brief.mission_id = Some(format!("mission-{name}"));
    brief
}

fn fixed_brief_is_stored_as_it_always_was(store: &dyn Store) {
    let registry = store.handle();
    let brief: Brief = serde_json::from_str(BRIEF_COMPACT).unwrap();
    registry.submit_brief(&brief).unwrap();
    let want = if registry.stores_indented_json() {
        BRIEF_INDENTED
    } else {
        BRIEF_COMPACT
    };
    assert_eq!(registry.stored_brief(&brief.key()).unwrap(), want);
    let filed = registry.filed_brief(&brief.key()).unwrap().unwrap();
    assert_eq!(filed.brief, brief);
    let data = &brief.data;
    assert_eq!(data.source.as_ref().unwrap().item, "o/r#7");
    assert_eq!(data.sleeper.as_ref().unwrap().window, "20261025T0300Z");
    assert_eq!(
        data.exposure.as_deref(),
        Some(&["brief:source".to_owned(), "cable:008".to_owned()][..])
    );
    assert_eq!(
        data.extras.len(),
        2,
        "keys of a brief dropped in by hand are kept"
    );
}

fn a_brief_row_an_older_station_left_reads_as_it_was(store: &dyn Store) {
    let registry = store.handle();
    let want = if registry.stores_indented_json() {
        BRIEF_INDENTED
    } else {
        BRIEF_COMPACT
    };
    let brief: Brief = serde_json::from_str(BRIEF_COMPACT).unwrap();
    registry.drop_brief(&brief.key(), want);
    assert_eq!(registry.list_new().unwrap(), [brief]);
}

fn lease_metadata_is_stored_as_it_always_was(store: &dyn Store) {
    let registry = store.handle();
    let brief: Brief = serde_json::from_str(BRIEF_COMPACT).unwrap();
    registry.submit_brief(&brief).unwrap();
    let meta: LeaseMeta = serde_json::from_str(LEASE_META).unwrap();
    let lease = registry
        .claim_with_lease(Some(&brief.key()), "station-a", DEFAULT_LEASE, meta.clone())
        .unwrap()
        .unwrap();
    assert_eq!(registry.stored_lease_meta(lease.key()).unwrap(), LEASE_META);
    assert_eq!(lease.meta(), &meta);
    assert_eq!(registry.lease(lease.key()).unwrap().unwrap().meta(), &meta);
    assert_eq!(
        meta.role(),
        None,
        "a role stored as null is no role, and stays null"
    );
}

fn a_filed_outcome_is_stored_as_it_always_was_and_older_rows_read_the_same(store: &dyn Store) {
    let registry = store.handle();
    for (name, ok, indented, compact, _) in OUTCOMES {
        let brief = brief_of(BRIEF_COMPACT, name);
        registry.submit_brief(&brief).unwrap();
        let claimed = registry.claim_new(Some(&brief.key())).unwrap().unwrap();
        let outcome = MissionOutcome::from_text(compact.as_bytes()).unwrap();
        assert_eq!(outcome.to_text(), compact, "{name}");
        registry.finish(&claimed, &outcome, ok, None, None).unwrap();
        let want = if registry.stores_indented_json() {
            indented
        } else {
            compact
        };
        assert_eq!(
            registry.stored_outcome(&brief.key()).unwrap(),
            want,
            "{name}"
        );
        let filed = registry.filed_brief(&brief.key()).unwrap().unwrap();
        assert_eq!(filed.outcome.as_ref(), Some(&outcome), "{name}");
        assert_eq!(filed.state, if ok { "done" } else { "failed" });

        // The same text, left as an older Station left it under another key.
        let older = format!("older-{name}");
        let record = registry.stored_brief(&brief.key()).unwrap();
        registry.drop_filed(&older, &filed.state, &record, want);
        let read = registry.filed_brief(&older).unwrap().unwrap();
        assert_eq!(read.outcome.as_ref(), Some(&outcome), "{name}");
    }
}

fn the_product_another_operation_reads_is_the_json_it_always_was(store: &dyn Store) {
    let registry = store.handle();
    for (name, ok, _, compact, product) in OUTCOMES {
        let brief = brief_of(BRIEF_COMPACT, name);
        registry.submit_brief(&brief).unwrap();
        let claimed = registry.claim_new(Some(&brief.key())).unwrap().unwrap();
        let outcome = MissionOutcome::from_text(compact.as_bytes()).unwrap();
        registry.finish(&claimed, &outcome, ok, None, None).unwrap();
        let filed = registry.filed_brief(&brief.key()).unwrap().unwrap();
        let answer = mission_product(registry.as_ref(), &filed, Limit::UNBOUNDED);
        assert_eq!(serde_json::to_string(&answer).unwrap(), product, "{name}");
    }
}

fn a_stored_outcome_that_is_no_known_state_is_refused_not_read_as_none(store: &dyn Store) {
    let registry = store.handle();
    let brief = brief_of(BRIEF_COMPACT, "bad");
    registry.submit_brief(&brief).unwrap();
    let claimed = registry.claim_new(Some(&brief.key())).unwrap().unwrap();
    registry
        .finish(&claimed, &MissionOutcome::bare(true), true, None, None)
        .unwrap();
    let record = registry.stored_brief(&brief.key()).unwrap();
    for text in [
        r#"{"state":"vanished"}"#,
        r#"{"reason":"it never had a state"}"#,
        r#"{"state":"done","run_ids":"not a list"}"#,
        r#""done""#,
        "null",
    ] {
        registry.drop_filed(&brief.key(), "done", &record, text);
        let refused = registry.filed_brief(&brief.key()).unwrap_err();
        assert_eq!(refused.kind(), std::io::ErrorKind::InvalidData, "{text}");
    }
}

fn a_stored_brief_whose_data_is_not_what_it_names_is_refused(store: &dyn Store) {
    let registry = store.handle();
    let brief = brief_of(BRIEF_COMPACT, "worse");
    registry.submit_brief(&brief).unwrap();
    let record = registry.stored_brief(&brief.key()).unwrap();
    let outcome = MissionOutcome::bare(true).to_text();
    for (name, wrong) in [
        ("review", r#""review":"two""#),
        ("exposure", r#""exposure":"brief:source""#),
        ("retakes", r#""retakes":"twice""#),
    ] {
        // Swaps the key's value for one of the wrong shape, in whichever layout it is stored.
        let value = format!("\"{name}\":");
        let data = record.find("\"data\":").expect("the brief has data");
        let at = data + record[data..].find(&value).expect("the fixture names it");
        let end = value_end(&record, at + value.len());
        let spoiled = format!("{}{}{}", &record[..at], wrong, &record[end..]);
        registry.drop_filed(&brief.key(), "done", &spoiled, &outcome);
        let refused = registry.filed_brief(&brief.key()).unwrap_err();
        assert_eq!(refused.kind(), std::io::ErrorKind::InvalidData, "{name}");
    }
}

/// The end of the JSON value that starts at or after `from`, in a text whose strings hold no
/// brackets.
fn value_end(text: &str, from: usize) -> usize {
    let bytes = text.as_bytes();
    let mut index = from;
    while bytes[index].is_ascii_whitespace() {
        index += 1;
    }
    let mut depth = 0_i32;
    let mut quoted = false;
    while index < bytes.len() {
        match bytes[index] {
            b'"' => quoted = !quoted,
            b'{' | b'[' if !quoted => depth += 1,
            b'}' | b']' if !quoted => {
                if depth == 0 {
                    return index;
                }
                depth -= 1;
                if depth == 0 {
                    return index + 1;
                }
            }
            b',' if !quoted && depth == 0 => return index,
            _ => {}
        }
        index += 1;
    }
    index
}

backend_tests!(
    fixed_brief_is_stored_as_it_always_was,
    a_brief_row_an_older_station_left_reads_as_it_was,
    lease_metadata_is_stored_as_it_always_was,
    a_filed_outcome_is_stored_as_it_always_was_and_older_rows_read_the_same,
    the_product_another_operation_reads_is_the_json_it_always_was,
    a_stored_outcome_that_is_no_known_state_is_refused_not_read_as_none,
    a_stored_brief_whose_data_is_not_what_it_names_is_refused
);
