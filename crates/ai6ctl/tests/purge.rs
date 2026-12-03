//! `ai6ctl missions delete` and `ai6ctl runs delete` against a stand-in gateway that records
//! what it was asked.

use std::process::Command;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::{Method, StatusCode, Uri};
use axum::response::IntoResponse;
use axum::routing::any;
use serde_json::json;

type Seen = Arc<Mutex<Vec<(String, String)>>>;

async fn stand_in(
    State(seen): State<Seen>,
    method: Method,
    uri: Uri,
    body: String,
) -> impl IntoResponse {
    seen.lock()
        .unwrap()
        .push((method.to_string(), format!("{uri}{body}")));
    match (method.as_str(), uri.path()) {
        ("POST", "/v1/user/operations/G/missions/purge") => {
            let dry_run = serde_json::from_str::<serde_json::Value>(&body).unwrap()["dry_run"] == true;
            let due = json!([
                {"mission_id": "u-1", "handle": "G-1", "settled_at": 1.0},
                {"mission_id": "u-2", "handle": "G-2", "settled_at": 2.0},
            ]);
            if dry_run {
                axum::Json(json!({"operation_id": "G", "dry_run": true, "kept_for_secs": 3600,
                    "due": due, "more": true}))
                .into_response()
            } else {
                axum::Json(json!({"operation_id": "G", "dry_run": false, "kept_for_secs": 3600,
                    "due": due, "more": false, "attempts": [
                        {"mission": "u-1", "status": 200, "deleted": {
                            "operation_id": "G", "mission_id": "u-1",
                            "handle": "G-1", "removed": {"briefs": 1}
                        }},
                        {"mission": "u-2", "status": 409, "error": "the Mission is working"},
                    ]}))
                .into_response()
            }
        }
        ("GET", "/v1/missions/search") => axum::Json(json!({
            "missions": [
                {"mission_id": "u-1", "handle": "G-1", "operation_id": "G", "state": "failed",
                 "title": "never started", "runs": 0, "attempts": 1, "created": "2026-01-01T00:00:00Z"},
                {"mission_id": "u-2", "handle": "G-2", "operation_id": "G", "state": "failed",
                 "title": "ran twice", "runs": 2, "attempts": 2, "created": "2026-01-01T00:00:00Z"},
                {"mission_id": "u-3", "handle": "G-3", "operation_id": "G", "state": "failed",
                 "title": "still claimed", "runs": 0, "attempts": 1, "created": "2026-01-01T00:00:00Z"},
            ],
            "more": false,
        }))
        .into_response(),
        ("DELETE", "/v1/user/operations/G/missions/u-3") => (
            StatusCode::CONFLICT,
            axum::Json(json!({"error": "the Mission is claimed, and only a done or failed Mission is deleted"})),
        )
            .into_response(),
        ("DELETE", path) if path.starts_with("/v1/user/operations/G/missions/") => {
            let id = path.rsplit('/').next().unwrap();
            axum::Json(json!({
                "operation_id": "G", "mission_id": id, "handle": format!("G-{}", &id[2..]),
                "removed": {"briefs": 1, "runs": 2},
            }))
            .into_response()
        }
        ("DELETE", "/v1/user/runs/r-1") => axum::Json(json!({
            "operation_id": "G", "mission_id": "u-1", "handle": "G-1.1", "run_id": "r-1",
            "removed": {"runs": 1, "final_reports": 1},
        }))
        .into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn serve() -> (String, Seen) {
    let seen = Seen::default();
    let app = Router::new()
        .fallback(any(stand_in))
        .with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (base, seen)
}

async fn ai6ctl(server: &str, args: &[&str]) -> (bool, String, String) {
    let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    let server = server.to_owned();
    tokio::task::spawn_blocking(move || {
        let output = Command::new(env!("CARGO_BIN_EXE_ai6ctl"))
            .arg("--server")
            .arg(server)
            .args(args)
            .env("UNEX_ACCESS_TOKEN", "token")
            .output()
            .unwrap();
        (
            output.status.success(),
            String::from_utf8(output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap(),
        )
    })
    .await
    .unwrap()
}

fn deletes(seen: &Seen) -> Vec<String> {
    seen.lock()
        .unwrap()
        .iter()
        .filter(|(method, _)| method == "DELETE")
        .map(|(_, uri)| uri.clone())
        .collect()
}

#[tokio::test]
async fn the_bulk_form_lists_what_it_would_delete_and_deletes_nothing_without_yes() {
    let (server, seen) = serve().await;
    let (ok, out, err) = ai6ctl(
        &server,
        &[
            "missions",
            "delete",
            "--operation",
            "G",
            "--state",
            "failed",
            "--no-runs",
        ],
    )
    .await;
    assert!(ok, "{err}");
    assert!(
        out.contains("would delete\tG-1\t0 runs\tnever started"),
        "{out}"
    );
    assert!(out.contains("would delete\tG-3"), "{out}");
    assert!(
        !out.contains("G-2"),
        "a Mission with Runs is not matched: {out}"
    );
    assert!(
        out.contains("nothing was deleted") && out.contains("--yes"),
        "{out}"
    );
    assert_eq!(deletes(&seen), Vec::<String>::new());
}

#[tokio::test]
async fn the_bulk_form_with_yes_deletes_each_match_and_fails_when_one_is_refused() {
    let (server, seen) = serve().await;
    let (ok, out, err) = ai6ctl(
        &server,
        &[
            "missions",
            "delete",
            "--operation",
            "G",
            "--state",
            "failed",
            "--no-runs",
            "--yes",
        ],
    )
    .await;
    assert!(!ok, "one Mission was refused: {out}");
    assert!(out.contains("deleted G-1: briefs=1 runs=2"), "{out}");
    assert!(
        err.contains("G-3") && err.contains("only a done or failed Mission"),
        "{err}"
    );
    assert!(err.contains("1 of 2 Missions were not deleted"), "{err}");
    assert_eq!(
        deletes(&seen),
        [
            "/v1/user/operations/G/missions/u-1",
            "/v1/user/operations/G/missions/u-3"
        ]
    );
}

#[tokio::test]
async fn one_mission_is_deleted_by_name_at_the_revision_given() {
    let (server, seen) = serve().await;
    let (ok, out, err) = ai6ctl(
        &server,
        &[
            "missions",
            "delete",
            "u-1",
            "--operation",
            "G",
            "--if-revision",
            "7",
        ],
    )
    .await;
    assert!(ok, "{err}");
    assert!(out.contains("deleted G-1"), "{out}");
    assert_eq!(
        deletes(&seen),
        ["/v1/user/operations/G/missions/u-1?if_revision=7"]
    );
    // The bulk filters and a name are two ways to say it.
    let (ok, _, err) = ai6ctl(&server, &["missions", "delete", "u-1", "--yes"]).await;
    assert!(!ok && err.contains("cannot be used"), "{err}");
}

#[tokio::test]
async fn a_run_is_deleted_by_its_id() {
    let (server, seen) = serve().await;
    let (ok, out, err) = ai6ctl(&server, &["runs", "delete", "r-1"]).await;
    assert!(ok, "{err}");
    assert!(
        out.contains("deleted run r-1 of G-1.1: runs=1 final_reports=1"),
        "{out}"
    );
    assert_eq!(deletes(&seen), ["/v1/user/runs/r-1"]);
}

fn posts(seen: &Seen) -> Vec<String> {
    seen.lock()
        .unwrap()
        .iter()
        .filter(|(method, _)| method == "POST")
        .map(|(_, uri)| uri.clone())
        .collect()
}

#[tokio::test]
async fn a_purge_lists_what_is_due_and_asks_for_no_delete_without_yes() {
    let (server, seen) = serve().await;
    for flags in [
        &["--operation", "G"][..],
        &["--operation", "G", "--dry-run"][..],
    ] {
        let mut args = vec!["missions", "purge"];
        args.extend_from_slice(flags);
        let (ok, out, err) = ai6ctl(&server, &args).await;
        assert!(ok, "{err}");
        assert!(out.contains("would delete\tG-1"), "{out}");
        assert!(out.contains("would delete\tG-2"), "{out}");
        assert!(out.contains("more are due than one pass takes"), "{out}");
        assert!(
            out.contains("nothing was deleted") && out.contains("--yes"),
            "{out}"
        );
    }
    assert_eq!(deletes(&seen), Vec::<String>::new());
    for sent in posts(&seen) {
        assert!(sent.ends_with(r#"{"dry_run":true}"#), "{sent}");
    }
}

#[tokio::test]
async fn a_purge_with_yes_deletes_and_fails_when_one_is_refused() {
    let (server, seen) = serve().await;
    let (ok, out, err) = ai6ctl(&server, &["missions", "purge", "--operation", "G", "--yes"]).await;
    assert!(!ok, "one Mission was refused");
    assert!(out.contains("deleted G-1: briefs=1"), "{out}");
    assert!(err.contains("G-2: the Mission is working"), "{err}");
    assert!(err.contains("1 of 2 Missions were not deleted"), "{err}");
    assert!(posts(&seen)[0].ends_with(r#"{"dry_run":false}"#));
    let (ok, _, err) = ai6ctl(
        &server,
        &[
            "missions",
            "purge",
            "--operation",
            "G",
            "--yes",
            "--dry-run",
        ],
    )
    .await;
    assert!(!ok && err.contains("cannot be used"), "{err}");
}
