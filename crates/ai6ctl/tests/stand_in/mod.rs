//! A stand-in gateway for fixed tests of what `ai6ctl` sends and prints: it answers each
//! `METHOD path` with a canned reply and records the request. A request body is written as JSON
//! with its keys sorted, so a fixture holds what was said and not the order it was said in.

use std::collections::HashMap;
use std::io::Write as _;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::{Method, StatusCode, Uri};
use axum::response::IntoResponse;
use axum::routing::any;

/// One canned reply: the status and the body text.
pub type Reply = (u16, &'static str);

/// The replies of each `METHOD /path` in order; the last repeats.
pub type Replies = Vec<(&'static str, Vec<Reply>)>;

/// One run of the command.
pub struct Case {
    pub args: &'static [&'static str],
    pub stdin: &'static str,
    pub env: &'static [(&'static str, &'static str)],
}

pub const fn case(args: &'static [&'static str]) -> Case {
    Case {
        args,
        stdin: "",
        env: &[],
    }
}

struct Book {
    seen: Vec<String>,
    replies: HashMap<String, Vec<Reply>>,
    given: HashMap<String, usize>,
}

type Shared = Arc<Mutex<Book>>;

fn sorted(value: serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match value {
        Value::Object(map) => {
            let mut entries: Vec<_> = map.into_iter().collect();
            entries.sort_by(|left, right| left.0.cmp(&right.0));
            Value::Object(
                entries
                    .into_iter()
                    .map(|(key, value)| (key, sorted(value)))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        other => other,
    }
}

fn canonical(body: &str) -> String {
    serde_json::from_str::<serde_json::Value>(body)
        .map_or_else(|_| body.to_owned(), |value| sorted(value).to_string())
}

async fn answer(
    State(book): State<Shared>,
    method: Method,
    uri: Uri,
    body: String,
) -> impl IntoResponse {
    let mut book = book.lock().unwrap();
    book.seen
        .push(format!("{method} {uri} {}", canonical(&body)));
    let key = format!("{method} {}", uri.path());
    let Some(replies) = book.replies.get(&key).cloned() else {
        return (
            StatusCode::NOT_FOUND,
            [("content-type", "application/json")],
            r#"{"error":"no such route"}"#.to_owned(),
        )
            .into_response();
    };
    let at = book.given.entry(key).or_insert(0);
    let (status, text) = replies[(*at).min(replies.len() - 1)];
    *at += 1;
    (
        StatusCode::from_u16(status).unwrap(),
        [("content-type", "application/json")],
        text.to_owned(),
    )
        .into_response()
}

fn run(server: &str, case: &Case) -> (bool, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ai6ctl"));
    command
        .arg("--server")
        .arg(server)
        .args(case.args)
        .env("UNEX_ACCESS_TOKEN", "token")
        .env_remove("UNEX_PASSWORD")
        .env_remove("UNEX_CODE")
        .envs(case.env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(case.stdin.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    (
        output.status.success(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

/// Runs each case against the stand-in and compares what was sent and printed with `expected`;
/// an empty `expected` writes `fixture` (a file of `tests/fixtures/`) instead.
pub async fn check(fixture: &str, expected: &str, replies: Replies, cases: Vec<Case>) {
    let book: Shared = Arc::new(Mutex::new(Book {
        seen: Vec::new(),
        replies: replies
            .into_iter()
            .map(|(key, replies)| (key.to_owned(), replies))
            .collect(),
        given: HashMap::new(),
    }));
    let app = Router::new().fallback(any(answer)).with_state(book.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let mut text = String::new();
    for case in cases {
        let ran = {
            let server = server.clone();
            tokio::task::spawn_blocking(move || {
                let ran = run(&server, &case);
                (case.args, ran)
            })
            .await
            .unwrap()
        };
        let (args, (ok, out, err)) = ran;
        let sent = std::mem::take(&mut book.lock().unwrap().seen).join("|");
        text.push_str(&format!(
            "$ {}\nsent: {sent}\nok: {ok}\nstdout: {out:?}\nstderr: {err:?}\n\n",
            args.join(" ")
        ));
    }
    if expected.is_empty() {
        let path = format!("{}/tests/fixtures/{fixture}", env!("CARGO_MANIFEST_DIR"));
        std::fs::write(path, &text).unwrap();
    } else {
        assert_eq!(text, expected, "{text}");
    }
}
