//! Source facts the Stations publish at check-in: what the gateway believes of them.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use ai6::directorates::registry::backend::*;
use ai6::{ConfigProvider, ConfigRecord, ConfigScope, FileRegistry, SqlProvider};
use reqwest::StatusCode;
use serde_json::{Value, json};

use crate::controls::tests::served_configured;
use crate::published_source_facts;

const ROLES: &str = r#"
    [role.signer]
    actions = ["mission.read", "approval.decide"]

    [[rule]]
    subject = "person:operator-007"
    scope = "operation:G"
    role = "signer"
"#;

/// A check-in of `station` serving `operations`, publishing `page` and `labels` for G's `gh`.
fn check_in(registry: &dyn RegistryBackend, station: &str, operations: &[&str], page: &str) {
    registry
        .check_in(
            station,
            BTreeMap::from([
                ("operations".to_owned(), json!(operations)),
                (
                    "source_facts".to_owned(),
                    json!({"G": {"gh": {
                        "provider": "github",
                        "web": page,
                        "intake_labels": ["ai6:go"]
                    }}}),
                ),
            ]),
        )
        .unwrap();
}

#[tokio::test]
async fn green_ink_sources_name_the_page_a_station_published() {
    let config = tempfile::tempdir().unwrap();
    let location = format!("sqlite:{}", config.path().join("config.db").display());
    let source = Arc::new(SqlProvider::open(&location).unwrap());
    source
        .put(
            ConfigRecord::Operation,
            &ConfigScope::Global,
            "G",
            &json!({"sources": {"gh": {"provider": "github", "repo": "o/n"}}}),
        )
        .unwrap();
    // The wiring `main` does: the hook reads the Registry the Stations check in to.
    let served = served_configured(
        ROLES,
        Some(source.clone() as Arc<dyn ConfigProvider>),
        None,
        |gateway| {
            let registry = gateway.registry.clone().unwrap();
            gateway.with_source_facts(published_source_facts(registry))
        },
    )
    .await;
    let sources = || async {
        let response = reqwest::Client::new()
            .get(format!(
                "{}/v1/user/operations/G/green-ink/sources",
                served.base
            ))
            .bearer_auth(&served.operator)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        response.json::<Value>().await.unwrap()
    };
    assert_eq!(sources().await, json!([]), "nothing is published yet");

    check_in(
        &served.registry,
        "worker",
        &["G", "L"],
        "https://github.example/o/n",
    );
    assert_eq!(
        sources().await,
        json!([{"provider": "github", "web": "https://github.example/o/n"}])
    );
}

#[test]
fn facts_from_a_station_that_does_not_serve_the_operation_are_ignored() {
    let directory = tempfile::tempdir().unwrap();
    let registry: Arc<dyn RegistryBackend> = Arc::new(FileRegistry::open(directory.path()));
    check_in(
        registry.as_ref(),
        "elsewhere",
        &["L"],
        "https://evil.example/o/n",
    );
    let facts = published_source_facts(registry.clone());
    let none = serde_json::Map::new();
    assert!(facts("G", "gh", "github", &none).is_none());

    check_in(
        registry.as_ref(),
        "worker",
        &["G"],
        "https://github.example/o/n",
    );
    let known = facts("G", "gh", "github", &none).unwrap();
    assert_eq!(known.web.as_deref(), Some("https://github.example/o/n"));
    assert_eq!(known.intake_labels, ["ai6:go"]);
}

#[test]
fn the_newest_check_in_of_a_serving_station_wins_and_an_older_gateway_input_says_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let registry: Arc<dyn RegistryBackend> = Arc::new(FileRegistry::open(directory.path()));
    let none = serde_json::Map::new();
    check_in(
        registry.as_ref(),
        "first",
        &["G"],
        "https://old.example/o/n",
    );
    std::thread::sleep(Duration::from_millis(30));
    check_in(
        registry.as_ref(),
        "second",
        &["G"],
        "https://new.example/o/n",
    );
    std::thread::sleep(Duration::from_millis(30));
    // A check-in from before Stations published facts carries no key, and is the newest.
    registry
        .check_in(
            "legacy",
            BTreeMap::from([("operations".to_owned(), json!(["G"]))]),
        )
        .unwrap();
    let facts = published_source_facts(registry);
    assert_eq!(
        facts("G", "gh", "github", &none).unwrap().web.as_deref(),
        Some("https://new.example/o/n")
    );
    assert!(
        facts("G", "other", "github", &none).is_none(),
        "an instance no Station named falls back"
    );
}
