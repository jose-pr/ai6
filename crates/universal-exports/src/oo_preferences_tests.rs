use ai6::directorates::registry::backend::AuditStore;
use reqwest::{Client, Method, StatusCode};
use serde_json::{Value, json};

use crate::controls::tests::served_with;

#[tokio::test]
async fn oo_preferences_are_private_validated_and_audited() {
    let served = served_with(
        r#"
        [role.admin]
        actions = ["account.manage"]
        [[rule]]
        subject = "person:operator-007"
        scope = "config:accounts"
        role = "admin"
        "#,
    )
    .await;
    let client = Client::new();
    let url = format!("{}/v1/user/oo-preferences", served.base);
    let request = |method, token: &str| client.request(method, &url).bearer_auth(token);
    let get = |token: &str| request(Method::GET, token);
    let put = |token: &str, settings: Value| request(Method::PUT, token).json(&settings);

    assert_eq!(
        get(&served.viewer).send().await.unwrap().status(),
        StatusCode::OK,
        "the signed-in person's preferences route is served"
    );
    assert_eq!(
        client.get(&url).send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        client
            .put(&url)
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );

    let saved = json!({"appearance": {"theme": "dusk"}, "chat": {"width": 420}});
    let response = put(&served.viewer, saved.clone()).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({"settings": saved})
    );
    for invalid in [
        json!({"person_id": "operator-007"}),
        json!({"chat": {"width": 1}}),
        json!({"appearance": {"theme": "unknown"}}),
        json!({"pages": {"audit": 0}}),
        json!({"assets": {"cdn": "all"}}),
    ] {
        assert_eq!(
            put(&served.viewer, invalid).send().await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
    }
    for method in [Method::GET, Method::PUT] {
        let response = request(method, &served.viewer)
            .query(&[("person_id", "operator-007")])
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    let mine = get(&served.viewer).send().await.unwrap();
    assert_eq!(mine.headers()["cache-control"], "no-store");
    assert_eq!(
        mine.json::<Value>().await.unwrap(),
        json!({"settings": saved})
    );
    assert_eq!(
        get(&served.operator)
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap(),
        json!({"settings": null})
    );
    let as_admin = get(&served.operator).query(&[("person_id", "viewer-007")]);
    assert_eq!(
        as_admin
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap(),
        json!({"settings": saved})
    );
    let edited = json!({"pages": {"audit": 50}});
    assert_eq!(
        put(&served.operator, edited.clone())
            .query(&[("person_id", "viewer-007")])
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        get(&served.viewer)
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap(),
        json!({"settings": edited})
    );

    let audit: Vec<_> = served
        .registry
        .list_audit(20)
        .unwrap()
        .into_iter()
        .filter(|event| event.action == "oo_preferences.write_requested")
        .collect();
    assert_eq!(audit.len(), 2);
    assert!(audit.iter().all(|event| event.target == "viewer-007"));
    assert!(audit.iter().any(|event| event.actor == "viewer-007"));
    assert!(audit.iter().any(|event| event.actor == "operator-007"));
}
