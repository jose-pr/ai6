//! Fixed request and output fixtures for the configuration editor.

use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, Method, Uri};
use axum::routing::any;
use serde_json::{Value, json};

#[derive(Debug, PartialEq)]
struct Request {
    method: Method,
    path: String,
    revision: Option<String>,
    body: Option<Value>,
}

type Requests = Arc<Mutex<Vec<Request>>>;

async fn gateway(
    State(requests): State<Requests>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: String,
) -> axum::Json<Value> {
    let answer = match (method.as_str(), uri.path()) {
        ("GET", "/v1/board") => json!([{
            "operation_id": "G", "mission_id": "M-1", "run_id": "run-1", "sequence": 1
        }]),
        ("GET", "/v1/stations") => json!({
            "stations": [{
                "station_id": "station-1", "healthy": true, "headquarters": true,
                "seen": 1.0, "roles": [], "running": 0, "capacity": 1, "operations": ["G"],
                "queue": [{"mission_id":"M-1", "operation_id":"G", "state":"queued", "failures":0}]
            }]
        }),
        ("POST", "/v1/user/operations/G/missions/M-1/actions") => {
            let request: Value = serde_json::from_str(&body).unwrap();
            json!({
                "control_id": "control-1", "operation_id": "G", "mission_id": "M-1",
                "action": request["action"], "station_id": "station-1", "status": "applied",
                "state": "blocked", "reason": null, "requested_by": "m",
                "requested_at": 1.0, "expires_at": 10.0, "queued_ahead": 0
            })
        }
        ("GET", "/v1/user/roster/charge/schema") => json!({
            "schema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "agent": { "type": "string" },
                    "max_turns_per_hour": {
                        "anyOf": [{ "type": "integer" }, { "const": "none" }]
                    }
                }
            },
            "form": {},
            "key": { "title": "Charge", "description": "" }
        }),
        ("GET", "/v1/user/roster/charge") => json!({
            "kind": "charge", "revision": "8", "writable": true,
            "records": [{
                "key": "operation:G", "revision": "r1",
                "definition": { "agent": "007", "max_turns_per_hour": 4 }
            }]
        }),
        ("POST", "/v1/user/resources/apply") => json!({
            "applied": false,
            "records": [{
                "kind": "charge", "key": "operation:G", "change": "changed", "revision": "r2"
            }],
            "weakened": ["charge limit raised"]
        }),
        ("GET", "/v1/user/resources") => json!([{
            "kind": "charge", "route": "charges", "resource": "config:roster",
            "read": "roster.read", "manage": "roster.manage", "allowed": ["roster.read"],
            "station_scoped": false, "singleton": false, "live": true
        }]),
        ("PUT" | "DELETE", "/v1/user/roster/charge/operation:G") => json!({"revision": "r2"}),
        _ => panic!("unexpected request: {method} {uri}"),
    };
    requests.lock().unwrap().push(Request {
        method,
        path: uri.to_string(),
        revision: headers
            .get("if-match")
            .map(|value| value.to_str().unwrap().to_owned()),
        body: (!body.is_empty()).then(|| serde_json::from_str(&body).unwrap()),
    });
    axum::Json(answer)
}

#[tokio::test]
async fn mission_run_and_queue_controls_keep_their_request_bodies_and_output() {
    let (server, requests) = serve().await;
    for (mut args, action, body, read) in [
        (
            vec!["mission", "cancel", "M-1", "--operation", "G"],
            "cancel",
            json!({"action":"cancel","idempotency_key":"fixture"}),
            None,
        ),
        (
            vec![
                "mission",
                "retry",
                "M-1",
                "--operation",
                "G",
                "--agent",
                "008",
            ],
            "retry",
            json!({"action":"retry","agent":"008","idempotency_key":"fixture"}),
            None,
        ),
        (
            vec![
                "mission",
                "resume",
                "M-1",
                "--operation",
                "G",
                "--message",
                "carry on",
            ],
            "resume",
            json!({"action":"resume","idempotency_key":"fixture","message":"carry on"}),
            None,
        ),
        (
            vec!["run", "interrupt", "run-1"],
            "interrupt",
            json!({"action":"interrupt","idempotency_key":"fixture","run_id":"run-1"}),
            Some("/v1/board"),
        ),
        (
            vec!["exec", "M-1", "--operation", "G", "--agent", "008"],
            "retry",
            json!({"action":"retry","agent":"008","idempotency_key":"fixture"}),
            Some("/v1/board"),
        ),
        (
            vec!["exec", "run-1", "--message", "carry on"],
            "resume",
            json!({"action":"resume","idempotency_key":"fixture","message":"carry on"}),
            Some("/v1/board"),
        ),
        (
            vec!["station", "queue", "drop", "station-1", "M-1"],
            "drop",
            json!({"action":"drop","idempotency_key":"fixture","station":"station-1"}),
            Some("/v1/stations"),
        ),
        (
            vec!["station", "queue", "reload", "station-1", "M-1"],
            "reload",
            json!({"action":"reload","idempotency_key":"fixture","station":"station-1"}),
            Some("/v1/stations"),
        ),
    ] {
        args.extend(["--idempotency-key", "fixture"]);
        assert_eq!(
            invoke(&server, &args, None).await,
            format!(
                "CONTROL\tACTION\tMISSION\tSTATION\tSTATUS\tSTATE\tREASON\ncontrol-1\t{action}\tM-1\tstation-1\tapplied\tblocked\t-\n"
            ),
            "{args:?}",
        );
        let mut expected = Vec::new();
        if let Some(path) = read {
            expected.push(Request {
                method: Method::GET,
                path: path.to_owned(),
                revision: None,
                body: None,
            });
        }
        expected.push(expect(
            Method::POST,
            "operations/G/missions/M-1/actions",
            None,
            Some(body),
        ));
        assert_eq!(
            std::mem::take(&mut *requests.lock().unwrap()),
            expected,
            "{args:?}"
        );
    }
}

async fn serve() -> (String, Requests) {
    let requests = Requests::default();
    let app = Router::new()
        .fallback(any(gateway))
        .with_state(requests.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (server, requests)
}

async fn invoke(server: &str, args: &[&str], editor: Option<&str>) -> String {
    let server = server.to_owned();
    let args: Vec<_> = args.iter().map(|arg| (*arg).to_owned()).collect();
    let editor = editor.map(str::to_owned);
    tokio::task::spawn_blocking(move || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ai6ctl"));
        command
            .arg("--server")
            .arg(server)
            .args(args)
            .env("UNEX_ACCESS_TOKEN", "fixture")
            .stdin(Stdio::null());
        if let Some(editor) = editor {
            command.env("EDITOR", editor);
        }
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    })
    .await
    .unwrap()
}

fn expect(method: Method, path: &str, revision: Option<&str>, body: Option<Value>) -> Request {
    Request {
        method,
        path: format!("/v1/user/{path}"),
        revision: revision.map(|revision| format!("\"{revision}\"")),
        body,
    }
}

#[tokio::test]
async fn reads_and_writes_keep_the_config_editor_wire_format() {
    let (server, requests) = serve().await;
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), "[charge.\"operation:G\"]\nagent = \"008\"\n").unwrap();
    let list = || expect(Method::GET, "roster/charge", None, None);
    let changed = "charge/operation:G configured\nrevision\tr2\n";
    for (args, output, expected) in [
        (
            vec!["get", "charge", "operation:G", "agent"],
            "007\n",
            vec![list()],
        ),
        (
            vec![
                "set",
                "charge",
                "operation:G",
                "max_turns_per_hour=007",
                "--yes",
            ],
            changed,
            vec![
                expect(Method::GET, "roster/charge/schema", None, None),
                list(),
                expect(
                    Method::PUT,
                    "roster/charge/operation:G?confirm=true",
                    Some("r1"),
                    Some(json!({"agent": "007", "max_turns_per_hour": 7})),
                ),
            ],
        ),
        (
            vec!["unset", "charge", "operation:G", "max_turns_per_hour"],
            changed,
            vec![
                list(),
                expect(
                    Method::PUT,
                    "roster/charge/operation:G",
                    Some("r1"),
                    Some(json!({"agent": "007"})),
                ),
            ],
        ),
        (
            vec![
                "apply",
                "--format",
                "toml",
                "-f",
                file.path().to_str().unwrap(),
                "--dry-run",
            ],
            "charge/operation:G would be changed\nweakening\tcharge limit raised\ndry run: nothing stored\n",
            vec![expect(
                Method::POST,
                "resources/apply",
                None,
                Some(json!({
                    "confirm": false, "dry_run": true,
                    "records": [{"kind": "charge", "key": "operation:G", "definition": {"agent": "008"}}]
                })),
            )],
        ),
        (
            vec![
                "delete",
                "charge",
                "operation:G",
                "--force",
                "--if-revision",
                "r1",
            ],
            "charge/operation:G deleted\nrevision\tr2\n",
            vec![expect(
                Method::DELETE,
                "roster/charge/operation:G?force=true",
                Some("r1"),
                None,
            )],
        ),
        (
            vec!["api-resources"],
            concat!(
                "KIND\tROUTE\tREAD\tMANAGE\tRESOURCE\tSTATION\tSINGLETON\tLIVE\tALLOWED\n",
                "charge\tcharges\troster.read\troster.manage\tconfig:roster\tfalse\tfalse\ttrue\troster.read\n"
            ),
            vec![expect(Method::GET, "resources", None, None)],
        ),
    ] {
        let actual = invoke(&server, &args, None).await;
        assert_eq!(actual, output, "{args:?}");
        assert_eq!(
            std::mem::take(&mut *requests.lock().unwrap()),
            expected,
            "{args:?}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn edit_sends_only_the_saved_record_with_the_revision_it_read() {
    use std::os::unix::fs::PermissionsExt as _;

    let (server, requests) = serve().await;
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("editor");
    std::fs::write(
        &script,
        "#!/bin/sh\nprintf '%s\\n' '[charge.\"operation:G\"]' 'agent = \"008\"' > \"$1\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        invoke(&server, &["edit", "charge", "operation:G"], script.to_str()).await,
        "charge/operation:G configured\nrevision\tr2\n",
    );
    assert_eq!(
        *requests.lock().unwrap(),
        [
            expect(Method::GET, "roster/charge", None, None),
            expect(
                Method::PUT,
                "roster/charge/operation:G",
                Some("r1"),
                Some(json!({"agent": "008"}))
            ),
        ]
    );
}
