//! `ai6ctl access` and `ai6ctl accounts` against a stand-in gateway that records what it was
//! asked and answers as the real routes do.

use std::process::Command;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::IntoResponse;
use axum::routing::any;
use serde_json::{Value, json};

type Seen = Arc<Mutex<Vec<(String, String, Option<String>, Value)>>>;

const VIEW: &str = r#"{
  "revision": "r1", "writable": true,
  "roles": [
    {"name": "chief", "built_in": true, "editable": false, "actions": ["mission.read"]},
    {"name": "operator", "built_in": true, "editable": true, "actions": ["mission.read", "mission.create"]}
  ],
  "rules": [{"subject": "group:ops", "scope": "operation:G", "role": "operator", "propagate": false}],
  "delegable": {"actions": ["mission.read"], "default": true, "weakenings": []},
  "chief": {"stored": ["account:boss"], "host": ["account:root"]}
}"#;

async fn stand_in(
    State(seen): State<Seen>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: String,
) -> impl IntoResponse {
    let revision = headers
        .get("if-match")
        .and_then(|value| value.to_str().ok())
        .map(|value| value.trim_matches('"').to_owned());
    let json: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    seen.lock()
        .unwrap()
        .push((method.to_string(), uri.to_string(), revision.clone(), json));
    let path = uri.path();
    let refused = |reason: &str| {
        (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({ "error": reason })),
        )
            .into_response()
    };
    match (method.as_str(), path) {
        ("GET", "/v1/user/access") => (StatusCode::OK, VIEW.to_owned()).into_response(),
        ("GET", "/v1/user/operations/P/access") => {
            let mut view: Value = serde_json::from_str(VIEW).unwrap();
            view["operation_id"] = json!("P");
            view["inherited"] = json!([]);
            view["bindings"] = json!([]);
            view["orphaned"] = json!([]);
            view["delegable"] = json!(["mission.read"]);
            axum::Json(view).into_response()
        }
        ("GET", "/v1/user/access/sign-in") => axum::Json(json!({
            "revision": "r1", "writable": true, "policy": {"config": {"rule": []}},
            "in_force": true, "offers_nothing": true
        }))
        .into_response(),
        ("GET", "/v1/user/access/check") => axum::Json(
            json!({"allowed": true, "tier": "global", "rule_index": 0, "role": "operator"}),
        )
        .into_response(),
        ("GET", "/v1/user/accounts") => {
            axum::Json(json!([{"id": "a-id", "name": "ann", "groups": ["ops"], "disabled": false}]))
                .into_response()
        }
        ("PUT", "/v1/user/accounts/ann") => axum::Json(json!({
            "account": {"id":"a-id","name":"ann","groups":["ops"],"disabled":false},
            "secret": "s3cret"
        }))
        .into_response(),
        ("POST", "/v1/user/accounts/ann/secret") => axum::Json(json!({
            "account": {"id":"a-id","name":"ann","groups":["ops"],"disabled":false},
            "secret": "n3w-s3cret"
        }))
        .into_response(),
        ("GET" | "POST", "/v1/user/accounts/ann/pins") => axum::Json(json!({
            "pins": ["sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"],
            "matches": [{"field": "san.email", "value": "ann@example.org"}],
            "max_pins": 4
        }))
        .into_response(),
        ("PUT", "/v1/user/accounts/boss") => {
            refused("only a chief changes an account that is chief")
        }
        (_, p) if p.contains("/roles/bad") => refused("bad is not allowed"),
        (_, p)
            if p.starts_with("/v1/user/access")
                || p.starts_with("/v1/user/operations/P/access") =>
        {
            if revision.as_deref() == Some("r1") && path == "/v1/user/access/sign-in" {
                axum::Json(json!({"revision": "r2", "offers_nothing": false})).into_response()
            } else if revision.as_deref() == Some("r1") {
                axum::Json(json!({"revision": "r2"})).into_response()
            } else {
                (
                    StatusCode::CONFLICT,
                    axum::Json(json!({"error": "changed since you read it"})),
                )
                    .into_response()
            }
        }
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

#[tokio::test]
async fn show_prints_the_policy_and_an_operation_s_own() {
    let (server, _) = serve().await;
    let (ok, out, err) = ai6ctl(&server, &["access", "show"]).await;
    assert!(ok, "{err}");
    assert_eq!(
        out,
        concat!(
            "revision\tr1\nwritable\ttrue\n",
            "role\tchief (built in, fixed)\tmission.read\n",
            "role\toperator\tmission.read,mission.create\n",
            "rule 0\tgroup:ops\toperation:G\toperator (this scope only)\n",
            "delegable\tmission.read (default)\nchief stored\taccount:boss\nchief host\taccount:root\n",
        )
    );
    let (ok, out, _) = ai6ctl(&server, &["access", "show", "--operation", "P"]).await;
    assert!(ok);
    assert_eq!(
        out,
        concat!(
            "revision\tr1\noperation\tP\nwritable\ttrue\n",
            "role\tchief (built in, fixed)\tmission.read\n",
            "role\toperator\tmission.read,mission.create\n",
            "rule 0\tgroup:ops\toperation:G\toperator (this scope only)\n",
        )
    );
    let (ok, _, err) = ai6ctl(&server, &["access", "show", "--operation", "Z"]).await;
    assert!(!ok && err.contains("404"), "{err}");
}

#[tokio::test]
async fn a_role_is_set_with_the_revision_read_and_a_refusal_prints_the_reason() {
    let (server, seen) = serve().await;
    let (ok, out, err) = ai6ctl(
        &server,
        &[
            "access",
            "role",
            "set",
            "reviewer",
            "--actions",
            "mission.read,run.read",
        ],
    )
    .await;
    assert!(ok, "{err}");
    assert_eq!(out, "role reviewer changed\n");
    let put = seen
        .lock()
        .unwrap()
        .iter()
        .find(|r| r.0 == "PUT")
        .cloned()
        .unwrap();
    assert_eq!(put.2.as_deref(), Some("r1"));
    assert_eq!(put.3, json!({"actions":["mission.read", "run.read"]}));
    let (ok, _, err) = ai6ctl(
        &server,
        &["access", "role", "set", "bad", "--actions", "x.y"],
    )
    .await;
    assert!(!ok && err.contains("bad is not allowed"), "{err}");
    let (ok, out, _) = ai6ctl(
        &server,
        &["access", "role", "remove", "reviewer", "--operation", "P"],
    )
    .await;
    assert!(ok && out.contains("changed"));
}

#[tokio::test]
async fn rules_export_and_import_carry_the_revision_and_a_stale_one_fails() {
    let (server, seen) = serve().await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("rules.toml");
    let path = file.to_str().unwrap();
    let (ok, _, err) = ai6ctl(&server, &["access", "rules", "export", path]).await;
    assert!(ok, "{err}");
    let written = std::fs::read_to_string(&file).unwrap();
    assert!(written.contains("revision = \"r1\"") && written.contains("propagate = false"));
    let (ok, out, err) = ai6ctl(&server, &["access", "rules", "import", path]).await;
    assert!(ok, "{err}");
    assert_eq!(out, "1 rules imported\n");
    let put = seen
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|r| r.0 == "PUT")
        .cloned()
        .unwrap();
    assert_eq!(put.2.as_deref(), Some("r1"));
    assert_eq!(
        put.3,
        json!({"rules":[{"subject":"group:ops","scope":"operation:G",
                         "role":"operator","propagate":false}]})
    );
    std::fs::write(&file, written.replace("r1", "old")).unwrap();
    let (ok, _, err) = ai6ctl(&server, &["access", "rules", "import", path]).await;
    assert!(!ok && err.contains("changed since you read it"), "{err}");
}

#[tokio::test]
async fn rules_export_and_import_take_any_format() {
    let (server, seen) = serve().await;
    let dir = tempfile::tempdir().unwrap();
    let expected = json!({"rules":[{"subject":"group:ops","scope":"operation:G",
                                     "role":"operator","propagate":false}]});
    let last_put = || {
        seen.lock()
            .unwrap()
            .iter()
            .rev()
            .find(|r| r.0 == "PUT")
            .cloned()
            .unwrap()
    };

    // Written as the extension says, and read back as it says.
    for name in [
        "rules.json",
        "rules.yaml",
        "rules.yml",
        "rules.cfg",
        "rules.toml",
    ] {
        let file = dir.path().join(name);
        let path = file.to_str().unwrap();
        let (ok, _, err) = ai6ctl(&server, &["access", "rules", "export", path]).await;
        assert!(ok, "{name}: {err}");
        let written = std::fs::read_to_string(&file).unwrap();
        if name.ends_with("json") {
            let document: Value = serde_json::from_str(&written).unwrap();
            assert_eq!(document["revision"], "r1", "{written}");
            assert_eq!(document["rule"][0]["propagate"], false, "{written}");
        } else if name.ends_with("yaml") || name.ends_with("yml") {
            assert!(written.contains("rule:"), "{written}");
            assert!(!written.contains("[[rule]]"), "{written}");
        } else {
            assert!(written.contains("[[rule]]"), "{written}");
        }
        let (ok, out, err) = ai6ctl(&server, &["access", "rules", "import", path]).await;
        assert!(ok, "{name}: {err}");
        assert_eq!(out, "1 rules imported\n", "{name}");
        let put = last_put();
        assert_eq!(put.2.as_deref(), Some("r1"), "{name}");
        assert_eq!(put.3, expected, "{name}");
    }

    // A hand-written file in a format the export did not write.
    let by_hand = dir.path().join("by_hand.yaml");
    std::fs::write(
        &by_hand,
        "revision: r1\nrule:\n  - subject: group:ops\n    scope: operation:G\n    role: operator\n    propagate: false\n",
    )
    .unwrap();
    let (ok, _, err) = ai6ctl(
        &server,
        &["access", "rules", "import", by_hand.to_str().unwrap()],
    )
    .await;
    assert!(ok, "{err}");
    assert_eq!(last_put().3, expected);

    // `-o` decides the format whatever the name says; a name that says nothing needs it.
    let named = dir.path().join("rules.txt");
    let path = named.to_str().unwrap();
    let (ok, _, err) = ai6ctl(&server, &["access", "rules", "export", path]).await;
    assert!(!ok && err.contains("the extension must be one of"), "{err}");
    let (ok, _, err) = ai6ctl(&server, &["access", "rules", "export", path, "-o", "json"]).await;
    assert!(ok, "{err}");
    let document: Value = serde_json::from_str(&std::fs::read_to_string(&named).unwrap()).unwrap();
    assert_eq!(document["revision"], "r1");
    let (ok, _, err) = ai6ctl(&server, &["access", "rules", "import", path]).await;
    assert!(!ok && err.contains("the extension must be one of"), "{err}");

    // A file that is not the rule list names itself.
    std::fs::write(&by_hand, "revision: r1\nrule:\n  - subject: x\n").unwrap();
    let (ok, _, err) = ai6ctl(
        &server,
        &["access", "rules", "import", by_hand.to_str().unwrap()],
    )
    .await;
    assert!(!ok && !err.is_empty(), "{err}");
}
#[tokio::test]
async fn delegable_chief_and_check() {
    let (server, seen) = serve().await;
    let (ok, out, err) = ai6ctl(
        &server,
        &["access", "delegable", "set", "mission.read,pool.read"],
    )
    .await;
    assert!(ok, "{err}");
    assert_eq!(out, "delegable set\n");
    let (ok, out, err) = ai6ctl(
        &server,
        &["access", "chief", "set", "account:boss", "group:staff"],
    )
    .await;
    assert!(ok, "{err}");
    assert_eq!(out, "chief list set\n");
    let puts: Vec<_> = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r.0 == "PUT")
        .cloned()
        .collect();
    assert_eq!(puts[0].3, json!({"actions":["mission.read", "pool.read"]}));
    assert_eq!(puts[1].3, json!({"chief":["account:boss", "group:staff"]}));
    let (ok, out, err) = ai6ctl(
        &server,
        &[
            "access",
            "check",
            "account:ann",
            "mission.create",
            "operation:G",
        ],
    )
    .await;
    assert!(ok, "{err}");
    assert_eq!(out.trim(), "allowed\ttier global\trule 0\trole operator");
    let (ok, _, _) = ai6ctl(&server, &["access", "delegable", "set"]).await;
    assert!(!ok, "no actions is a usage error");
}

#[tokio::test]
async fn accounts_list_create_groups_and_reset_print_the_secret_once() {
    let (server, seen) = serve().await;
    let (ok, out, err) = ai6ctl(&server, &["accounts"]).await;
    assert!(ok, "{err}");
    assert_eq!(out, "NAME\tGROUPS\tDISABLED\nann\tops\tfalse\n");
    let (ok, out, _) = ai6ctl(
        &server,
        &["accounts", "create", "ann", "--groups", "ops,qa"],
    )
    .await;
    assert!(ok);
    assert_eq!(out, "account ann created\npassword\ts3cret\n");
    let (ok, out, _) = ai6ctl(&server, &["accounts", "create", "ann"]).await;
    assert!(ok);
    assert_eq!(out, "account ann created\npassword\ts3cret\n");
    let (ok, out, err) = ai6ctl(&server, &["accounts", "reset-password", "ann"]).await;
    assert!(ok, "{err}");
    assert_eq!(out, "password\tn3w-s3cret\n");
    assert!(
        !err.contains("n3w-s3cret"),
        "the secret goes to stdout only"
    );
    let (ok, out, _) = ai6ctl(&server, &["accounts", "disable", "ann"]).await;
    assert!(ok);
    assert_eq!(out, "account ann disabled\n");
    let (ok, out, _) = ai6ctl(&server, &["accounts", "enable", "ann"]).await;
    assert!(ok);
    assert_eq!(out, "account ann enabled\n");
    let (ok, out, _) = ai6ctl(&server, &["accounts", "groups", "ann", "a,b"]).await;
    assert!(ok);
    assert_eq!(out, "groups of ann set\n");
    let (ok, _, err) = ai6ctl(&server, &["accounts", "disable", "boss"]).await;
    assert!(!ok && err.contains("only a chief"), "{err}");
    let seen = seen.lock().unwrap();
    let writes: Vec<_> = seen
        .iter()
        .filter(|(method, path, ..)| method != "GET" && path.starts_with("/v1/user/accounts/ann"))
        .map(|(method, path, _, body)| (method.as_str(), path.as_str(), body.clone()))
        .collect();
    assert_eq!(
        writes,
        [
            (
                "PUT",
                "/v1/user/accounts/ann",
                json!({"groups":["ops","qa"]})
            ),
            ("PUT", "/v1/user/accounts/ann", json!({})),
            ("POST", "/v1/user/accounts/ann/secret", Value::Null),
            ("PUT", "/v1/user/accounts/ann", json!({"disabled":true})),
            ("PUT", "/v1/user/accounts/ann", json!({"disabled":false})),
            ("PUT", "/v1/user/accounts/ann", json!({"groups":["a","b"]})),
        ]
    );
}

#[tokio::test]
async fn an_accounts_pins_are_listed_and_changed_in_one_request() {
    let (server, seen) = serve().await;
    let (ok, out, err) = ai6ctl(&server, &["accounts", "pins", "ann"]).await;
    assert!(ok, "{err}");
    assert_eq!(
        out,
        concat!(
            "pin\tsha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n",
            "map\tsan.email=ann@example.org\nmax\t4\n"
        )
    );
    let pin = format!("sha256:{}", "b".repeat(64));
    let (ok, _, err) = ai6ctl(
        &server,
        &[
            "accounts",
            "pins",
            "ann",
            "--add",
            &pin,
            "--map-remove",
            "san.email=old@example.org",
        ],
    )
    .await;
    assert!(ok, "{err}");
    let (_, _, _, body) = seen
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|(method, ..)| method == "POST")
        .cloned()
        .unwrap();
    assert_eq!(
        body,
        json!({
            "add": [pin], "remove": [], "match_add": [],
            "match_remove": [{"field": "san.email", "value": "old@example.org"}]
        })
    );
    let (ok, _, err) = ai6ctl(
        &server,
        &["accounts", "pins", "ann", "--map-add", "nonsense"],
    )
    .await;
    assert!(!ok && err.contains("not field=value"), "{err}");
}

#[tokio::test]
async fn the_sign_in_policy_is_shown_set_and_cleared_under_the_revision_read() {
    let (server, seen) = serve().await;
    let (ok, out, err) = ai6ctl(&server, &["access", "sign-in", "show"]).await;
    assert!(ok, "{err}");
    assert!(
        out.contains("offers nothing\ttrue") && out.contains("in force\ttrue"),
        "{out}"
    );
    assert!(out.contains(r#"policy	{"config":{"rule":[]}}"#), "{out}");

    let file = std::env::temp_dir().join(format!("ai6ctl-sign-in-{}.json", std::process::id()));
    std::fs::write(&file, r#"{"rule": [{"allow": [["password"]]}]}"#).unwrap();
    let (ok, out, err) = ai6ctl(
        &server,
        &[
            "access",
            "sign-in",
            "set",
            "--config",
            file.to_str().unwrap(),
        ],
    )
    .await;
    std::fs::remove_file(&file).unwrap();
    assert!(ok, "{err}");
    assert!(out.contains("sign-in policy set"), "{out}");
    let (ok, out, err) = ai6ctl(&server, &["access", "sign-in", "clear"]).await;
    assert!(ok && out.contains("cleared"), "{out}{err}");

    let seen = seen.lock().unwrap();
    let put = seen
        .iter()
        .find(|(method, uri, ..)| method == "PUT" && uri == "/v1/user/access/sign-in")
        .expect("a PUT");
    assert_eq!(put.2.as_deref(), Some("r1"));
    assert_eq!(
        put.3,
        json!({"config": {"rule": [{"allow": [["password"]]}]}})
    );
    assert!(
        seen.iter()
            .any(|(method, uri, revision, _)| method == "DELETE"
                && uri == "/v1/user/access/sign-in"
                && revision.as_deref() == Some("r1"))
    );
}

#[tokio::test]
async fn a_revision_named_on_the_command_line_is_the_one_sent_and_its_refusal_is_shown() {
    let (server, seen) = serve().await;
    let (ok, _, err) = ai6ctl(&server, &["access", "sign-in", "clear", "--revision", "r0"]).await;
    assert!(!ok && err.contains("409"), "{err}");
    let (ok, out, err) = ai6ctl(&server, &["access", "sign-in", "clear", "--revision", "r1"]).await;
    assert!(ok && out.contains("cleared"), "{out}{err}");
    let seen = seen.lock().unwrap();
    let sent: Vec<_> = seen
        .iter()
        .filter(|(method, ..)| method == "DELETE")
        .map(|(_, _, revision, _)| revision.clone())
        .collect();
    assert_eq!(sent, [Some("r0".to_owned()), Some("r1".to_owned())]);
    assert!(
        seen.iter().all(|(method, ..)| method != "GET"),
        "a named revision is not read first"
    );
}
