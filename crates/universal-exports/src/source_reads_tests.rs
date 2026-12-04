//! The routes that read an Operation's trackers through the Headquarters Station: what they
//! answer, as fixed JSON.

use ai6::directorates::registry::backend::*;
use ai6::directorates::registry::mission_issues::{IssueLink, LinkRelation, LinkState};
use reqwest::StatusCode;
use serde_json::{Value, json};

use crate::controls::tests::{STATION_TOKEN, Served, served};

/// The Headquarters Station: it takes each read and answers as `answer` says, until dropped.
fn headquarters(
    served: &Served,
    answer: impl Fn(&Value) -> Value + Send + 'static,
) -> tokio::task::JoinHandle<()> {
    let base = served.base.clone();
    tokio::spawn(async move {
        let client = reqwest::Client::new();
        loop {
            let Ok(response) = client
                .get(format!("{base}/v1/station/source-reads/next"))
                .query(&[("station", "hq"), ("wait_ms", "200")])
                .bearer_auth(STATION_TOKEN)
                .send()
                .await
            else {
                continue;
            };
            if response.status() != StatusCode::OK {
                continue;
            }
            let read: Value = response.json().await.unwrap();
            let _ = client
                .post(format!(
                    "{base}/v1/station/source-reads/{}/result",
                    read["id"].as_str().unwrap()
                ))
                .query(&[("station", "hq")])
                .bearer_auth(STATION_TOKEN)
                .json(&answer(&read))
                .send()
                .await;
        }
    })
}

async fn get(served: &Served, path: &str) -> (StatusCode, Value) {
    let response = reqwest::Client::new()
        .get(format!("{}{path}", served.base))
        .bearer_auth(&served.operator)
        .send()
        .await
        .unwrap();
    let status = response.status();
    (status, response.json().await.unwrap())
}

fn item(id: &str, title: &str) -> Value {
    json!({"tracker": "github", "id": id, "title": title, "state": "open",
           "labels": ["bug"], "assignees": ["ann"], "url": "https://ghe.example/o/r/issues/1",
           "updated": "2026-01-02T03:04:05Z", "author": "bob", "body": "Text."})
}

#[tokio::test]
async fn an_item_is_read_with_its_comments_and_the_missions_linked_to_it() {
    let served = served().await;
    served
        .registry
        .link_issue(&IssueLink {
            operation: "G".to_owned(),
            mission_id: "mission-g".to_owned(),
            tracker: "github".to_owned(),
            item: "o/r#1".to_owned(),
            url: None,
            relation: LinkRelation::Related,
            state: LinkState::Active,
            linked_by: "m".to_owned(),
            linked_at: 1.0,
            status_comment: None,
            phase: None,
            snapshot: None,
            branch: None,
        })
        .unwrap();
    let _hq = headquarters(&served, |read| {
        assert_eq!(read["item"], "o/r#1", "{read}");
        json!({"item": item("o/r#1", "Fix it"),
               "comments": [{"author": "ann", "role": "answers",
                             "at": "2026-01-02T04:00:00Z", "body": "Soon."}]})
    });
    let (status, found) = get(
        &served,
        "/v1/user/operations/G/source-item?tracker=github&item=o%2Fr%231",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert_eq!(
        found,
        json!({"item": item("o/r#1", "Fix it"),
               "comments": [{"author": "ann", "role": "answers",
                             "at": "2026-01-02T04:00:00Z", "body": "Soon."}],
               "missions": ["mission-g"], "error": null})
    );
}

#[tokio::test]
async fn a_listing_answers_its_items_and_a_reason_and_an_unread_item_answers_bad_gateway() {
    let served = served().await;
    let _hq = headquarters(&served, |read| {
        if read["tracker"] == "broken" {
            json!({"error": "the tracker said no"})
        } else if read["tracker"] == "partial" {
            json!({"items": [item("o/r#2", "Two")], "error": "one instance did not answer"})
        } else {
            json!({"items": [item("o/r#1", "One"), item("o/r#2", "Two")]})
        }
    });
    let (status, listed) = get(&served, "/v1/user/operations/G/source-items").await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(
        listed,
        json!({"items": [item("o/r#1", "One"), item("o/r#2", "Two")], "error": null})
    );
    let (status, listed) = get(
        &served,
        "/v1/user/operations/G/source-items?tracker=partial",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(
        listed,
        json!({"items": [item("o/r#2", "Two")], "error": "one instance did not answer"})
    );
    for path in [
        "/v1/user/operations/G/source-items?tracker=broken",
        "/v1/user/operations/G/source-item?tracker=broken&item=o%2Fr%231",
    ] {
        let (status, refused) = get(&served, path).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{path}");
        assert_eq!(refused, json!({"error": "the tracker said no"}), "{path}");
    }
}
