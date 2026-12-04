//! The bodies `ai6ctl` sends for a reason, a note or a line to say, and what it prints, against a
//! stand-in gateway that records each request. `fixtures/note_bodies.txt` holds both.

use std::process::Command;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::{Method, StatusCode, Uri};
use axum::response::IntoResponse;
use axum::routing::any;
use serde_json::json;

type Seen = Arc<Mutex<Vec<String>>>;

async fn stand_in(
    State(seen): State<Seen>,
    method: Method,
    uri: Uri,
    body: String,
) -> impl IntoResponse {
    seen.lock().unwrap().push(format!("{method} {uri} {body}"));
    let path = uri.path();
    if path.ends_with("/settle") {
        axum::Json(
            json!({"operation_id": "G", "mission_id": "M1", "station_id": "S1", "state": "failed"}),
        )
        .into_response()
    } else if path.ends_with("/withdraw") {
        axum::Json(json!({"mission_id": "M1", "state": "failed", "reason": "withdrawn"}))
            .into_response()
    } else if path.ends_with("/release") {
        axum::Json(json!({"missions": 2})).into_response()
    } else {
        (StatusCode::FORBIDDEN, axum::Json(json!({"error": "no"}))).into_response()
    }
}

async fn run(server: &str, args: &[&str]) -> (bool, String, String) {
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

#[tokio::test]
async fn each_command_sends_and_prints_what_the_fixture_records() {
    let seen: Seen = Arc::default();
    let app = Router::new()
        .fallback(any(stand_in))
        .with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let mut text = String::new();
    for args in [
        &[
            "mission",
            "settle",
            "M1",
            "--reason",
            "node lost \"for good\"",
            "--operation",
            "G",
        ][..],
        &[
            "mission",
            "withdraw",
            "M1",
            "--note",
            "duplicate é",
            "--operation",
            "G",
        ],
        &["mission", "withdraw", "M1", "--operation", "G"],
        &[
            "green-ink",
            "rework",
            "R1",
            "--operation",
            "G",
            "--note",
            "use the other path",
        ],
        &[
            "green-ink",
            "say",
            "--operation",
            "G",
            "R1",
            "is this safe?",
        ],
        &[
            "quarantine",
            "lift",
            "007",
            "--reason",
            "fixed",
            "--operation",
            "G",
        ],
        &["quarantine", "lift", "007", "--reason", "fixed", "--all"],
    ] {
        let (ok, out, err) = run(&server, args).await;
        let sent = seen.lock().unwrap().drain(..).collect::<Vec<_>>().join("|");
        text.push_str(&format!(
            "$ {}\nsent: {sent}\nok: {ok}\nstdout: {out:?}\nstderr: {err:?}\n\n",
            args.join(" ")
        ));
    }
    assert_eq!(text, include_str!("fixtures/note_bodies.txt"), "{text}");
}
