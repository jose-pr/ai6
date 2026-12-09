//! `ai6ctl stations unlink` against a stand-in gateway that records what it was asked.

use std::process::Command;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::{Method, StatusCode, Uri};
use axum::response::IntoResponse;
use axum::routing::any;

type Seen = Arc<Mutex<Vec<(String, String)>>>;

async fn stand_in(State(seen): State<Seen>, method: Method, uri: Uri) -> impl IntoResponse {
    seen.lock()
        .unwrap()
        .push((method.to_string(), uri.path().to_owned()));
    match (method.as_str(), uri.path()) {
        ("DELETE", "/v1/user/stations/worker/link") => StatusCode::NO_CONTENT,
        _ => StatusCode::NOT_FOUND,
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

#[tokio::test]
async fn unlink_removes_the_enrolment_through_the_gateway_and_says_when_there_is_none() {
    let (server, seen) = serve().await;
    let (ok, out, err) = ai6ctl(&server, &["stations", "unlink", "worker"]).await;
    assert!(ok, "{err}");
    assert!(
        out.contains("removed the link key of Station worker"),
        "{out}"
    );
    assert_eq!(
        seen.lock().unwrap().as_slice(),
        [(
            "DELETE".to_owned(),
            "/v1/user/stations/worker/link".to_owned()
        )]
    );
    let (ok, _, err) = ai6ctl(&server, &["stations", "unlink", "nobody"]).await;
    assert!(!ok, "a Station with no enrolment is not a success");
    assert!(!err.is_empty());
}
