//! What the user profile says a person holds: the action catalog, narrowed to them.

use crate::controls::tests::{Served, served_with};

async fn profile(served: &Served, token: &str) -> serde_json::Value {
    reqwest::Client::new()
        .get(format!("{}/v1/user/profile", served.base))
        .bearer_auth(token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

fn held(profile: &serde_json::Value, section: &str, key: &str, id: &str) -> Vec<String> {
    profile[section]
        .as_array()
        .unwrap()
        .iter()
        .find(|access| access[key] == id)
        .map(|access| serde_json::from_value(access["actions"].clone()).unwrap())
        .unwrap_or_default()
}

#[tokio::test]
async fn a_person_sees_mission_review_only_when_they_hold_it() {
    let served = served_with(
        r#"
        [role.reviewer]
        actions = ["mission.read", "mission.review"]

        [role.viewer]
        actions = ["mission.read"]

        [[rule]]
        subject = "person:operator-007"
        scope = "operation:G"
        role = "reviewer"

        [[rule]]
        subject = "person:viewer-007"
        scope = "operation:G"
        role = "viewer"
        "#,
    )
    .await;
    let reviewer = profile(&served, &served.operator).await;
    assert_eq!(
        held(&reviewer, "operations", "operation_id", "G"),
        ["mission.read", "mission.review"]
    );
    let viewer = profile(&served, &served.viewer).await;
    assert_eq!(
        held(&viewer, "operations", "operation_id", "G"),
        ["mission.read"]
    );
}

#[tokio::test]
async fn every_action_of_the_catalog_is_reachable_through_the_profile() {
    let list = |actions: &[&str]| {
        actions
            .iter()
            .map(|action| format!("{action:?}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let served = served_with(&format!(
        r#"
        [role.everything]
        actions = [{}]

        [role.station]
        actions = [{}]

        [[rule]]
        subject = "person:operator-007"
        scope = "operation:G"
        role = "everything"

        [[rule]]
        subject = "person:operator-007"
        scope = "station:worker"
        role = "station"
        "#,
        list(ai6::OPERATION_ACTIONS),
        list(ai6::STATION_ACTIONS),
    ))
    .await;
    let seen = profile(&served, &served.operator).await;
    assert_eq!(
        held(&seen, "operations", "operation_id", "G"),
        ai6::OPERATION_ACTIONS
    );
    assert_eq!(
        held(&seen, "stations", "station_id", "worker"),
        ai6::STATION_ACTIONS
    );
}

/// An action added to `ACTIONS` has to say where it means something, or this fails: the profile
/// reports those of an Operation and a Station, and the rest are held on what they act on.
#[test]
fn every_action_is_in_a_catalog_the_profile_reads_or_acts_elsewhere() {
    const ELSEWHERE: [&str; 10] = [
        "account.manage",
        "assistant.memory.admin",
        "assistant.own_agent",
        "compartment.manage",
        "compartment.read",
        "config.manage",
        "config.read",
        "plugin.manage",
        "roster.manage",
        "roster.read",
    ];
    for action in ai6::ACTIONS {
        assert!(
            ai6::OPERATION_ACTIONS.contains(action)
                || ai6::STATION_ACTIONS.contains(action)
                || ELSEWHERE.contains(action),
            "{action} is in no catalog the profile reads"
        );
    }
    for action in ai6::STATION_ACTIONS {
        assert!(ai6::ACTIONS.contains(action), "{action}");
    }
}

#[tokio::test]
async fn a_person_sees_what_they_hold_on_ms_own_reports() {
    let served = served_with(
        r#"
        [role.reader]
        actions = ["station.read"]

        [role.keeper]
        actions = ["station.read", "station.configure"]

        [[rule]]
        subject = "person:viewer-007"
        scope = "config:reports"
        role = "reader"

        [[rule]]
        subject = "person:operator-007"
        scope = "config:reports"
        role = "keeper"
        "#,
    )
    .await;
    assert_eq!(
        profile(&served, &served.viewer).await["reports"],
        serde_json::json!(["station.read"])
    );
    assert_eq!(
        profile(&served, &served.operator).await["reports"],
        serde_json::json!(["station.read", "station.configure"])
    );
}

async fn signed_in_as(served: &Served, person: &str) -> String {
    crate::issue_access_token_record(
        std::sync::Arc::new(served.registry.clone()),
        person.to_owned(),
        std::time::Duration::from_secs(600),
        ai6::TimeLimit::UNBOUNDED,
    )
    .await
    .ok()
    .unwrap()
    .token
}

#[tokio::test]
async fn a_person_with_directory_attributes_shows_given_initial_surname() {
    let served = served_with(crate::controls::tests::ROLES).await;
    let token = signed_in_as(&served, "ortiz-007").await;
    let shown = profile(&served, &token).await;
    assert_eq!(shown["display_name"], "Ana M. Ortiz Vega");
    assert_eq!(shown["initials"], "AO");
}

#[tokio::test]
async fn a_person_without_attributes_keeps_the_display_name() {
    let served = served_with(crate::controls::tests::ROLES).await;
    let shown = profile(&served, &served.operator).await;
    assert_eq!(shown["display_name"], "Ada Lovelace");
    assert!(
        shown.get("initials").is_none(),
        "no attributes, no initials: {shown}"
    );
}

#[test]
fn the_composed_name_leaves_out_missing_parts() {
    let person = |attributes: &[(&str, serde_json::Value)]| ai6::Person {
        id: "p".to_owned(),
        name: "p".to_owned(),
        display_name: Some("Vega, Ana".to_owned()),
        attributes: attributes
            .iter()
            .map(|(key, value)| {
                (
                    (*key).to_owned(),
                    guatiao_serde::from_serde(value.clone()).unwrap(),
                )
            })
            .collect(),
        ..ai6::Person::default()
    };
    let text = |value: &str| serde_json::json!(value);
    // No middle initial; the first element of an array is the value.
    let found = person(&[
        ("givenName", serde_json::json!(["ana", "x"])),
        ("sn", text("vega")),
    ]);
    assert_eq!(
        crate::principals::shown_name(&found).as_deref(),
        Some("ana vega")
    );
    assert_eq!(
        crate::principals::shown_initials(&found).as_deref(),
        Some("AV")
    );
    // A missing surname: the display name stands, and so does no initials.
    let partial = person(&[("givenName", text("Ana")), ("sn", text("  "))]);
    assert_eq!(
        crate::principals::shown_name(&partial).as_deref(),
        Some("Vega, Ana")
    );
    assert_eq!(crate::principals::shown_initials(&partial), None);
}

#[test]
fn an_attribute_that_is_not_text_names_no_one() {
    let person = |given: serde_json::Value| ai6::Person {
        id: "p".to_owned(),
        name: "p".to_owned(),
        display_name: Some("Vega, Ana".to_owned()),
        attributes: [
            ("givenName".to_owned(), given),
            ("sn".to_owned(), serde_json::json!("vega")),
        ]
        .into_iter()
        .map(|(key, value)| (key, guatiao_serde::from_serde(value).unwrap()))
        .collect(),
        ..ai6::Person::default()
    };
    for given in [
        serde_json::json!(7),
        serde_json::json!([]),
        serde_json::json!([7, "ana"]),
        serde_json::json!({"first": "ana"}),
        serde_json::json!(null),
        serde_json::json!(true),
    ] {
        let shown = person(given.clone());
        assert_eq!(
            crate::principals::shown_name(&shown).as_deref(),
            Some("Vega, Ana"),
            "{given}"
        );
        assert_eq!(crate::principals::shown_initials(&shown), None, "{given}");
    }
    let trimmed = person(serde_json::json!(["  ana  ", 7]));
    assert_eq!(
        crate::principals::shown_name(&trimmed).as_deref(),
        Some("ana vega")
    );
}
