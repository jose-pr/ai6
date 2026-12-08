//! `ai6ctl sleeper` against a real gateway.

use std::collections::BTreeMap;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use ai6::directorates::m::roster::{Operation, Roster};
use ai6::directorates::registry::backend::*;
use ai6::{
    Attempt, Authenticator, AuthorizationDecision, AuthorizationRequest, Authorizer, Directory,
    FileRegistry, Lookup, MemoryProvider, Person, Sleeper, Verdict,
    guatiao::library::ProviderError,
};
use serde_json::{Value, json};
use tokio::sync::oneshot;
use universal_exports::{AccessProviders, Gateway, GatewayConfig, GatewayLimits};

struct Everyone;

impl Authenticator for Everyone {
    fn authenticate(&self, _attempt: Attempt) -> Result<Verdict, ProviderError> {
        Ok(Verdict::Valid(Lookup {
            by: "name".to_owned(),
            value: "m".to_owned(),
            ..Default::default()
        }))
    }
}

impl Directory for Everyone {
    fn lookup(&self, _lookup: Lookup) -> Result<Option<Person>, ProviderError> {
        Ok(Some(Person {
            id: "person-m".to_owned(),
            name: "m".to_owned(),
            ..Person::default()
        }))
    }
}

impl Authorizer for Everyone {
    fn authorize(
        &self,
        _request: AuthorizationRequest,
    ) -> Result<AuthorizationDecision, ProviderError> {
        Ok(AuthorizationDecision {
            allowed: true,
            limits: BTreeMap::new(),
        })
    }
}

fn sleeper(standing: bool) -> Sleeper {
    Sleeper {
        schedule: "0 3 * * *".to_owned(),
        title: "Update dependencies".to_owned(),
        prompt: "Update the lockfile.".to_owned(),
        agent: None,
        role: Some("maintenance".to_owned()),
        priority: 0,
        stations: Vec::new(),
        standing,
        resume: false,
        on: None,
    }
}

async fn start() -> (
    String,
    String,
    oneshot::Sender<()>,
    FileRegistry,
    tempfile::TempDir,
) {
    let token = "exports-test-credential-with-more-than-32-bytes";
    let directory = tempfile::tempdir().unwrap();
    let registry = FileRegistry::open(directory.path());
    registry
        .check_in(
            "station-01",
            serde_json::from_value(serde_json::json!({ "operations": ["G"] })).unwrap(),
        )
        .unwrap();
    let mut operation = Operation::new("G");
    operation.sleepers.insert("deps".to_owned(), sleeper(false));
    operation.sleepers.insert("tidy".to_owned(), sleeper(true));
    let roster = Roster::builder().operation(operation).build().unwrap();
    let gateway = Gateway::with_registry(
        GatewayConfig::new(
            "https://exports.example",
            token,
            GatewayLimits::default(),
            Duration::from_secs(60),
            Duration::from_secs(30),
        )
        .unwrap(),
        Arc::new(registry.clone()),
    )
    .access_providers(AccessProviders::new(
        Arc::new(Everyone),
        Arc::new(Everyone),
        Arc::new(Everyone),
    ))
    .roster(Arc::new(MemoryProvider::new(roster)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (shutdown, stopped) = oneshot::channel();
    tokio::spawn(async move {
        let _ = axum::serve(listener, gateway.router())
            .with_graceful_shutdown(async {
                let _ = stopped.await;
            })
            .await;
    });
    let server = format!("http://{address}");
    let login: Value = reqwest::Client::new()
        .post(format!("{server}/v1/auth/login"))
        .header("origin", "https://exports.example")
        .header("x-forwarded-proto", "https")
        .json(&json!({"name": "m", "secret": "secret"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let access = login["token"].as_str().unwrap().to_owned();
    (server, access, shutdown, registry, directory)
}

async fn ai6ctl(server: &str, token: &str, args: &[&str]) -> std::process::Output {
    let (server, token) = (server.to_owned(), token.to_owned());
    let args = args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
    tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_ai6ctl"))
            .arg("--timeout")
            .arg("120")
            .arg("--server")
            .arg(server)
            .args(args)
            .env("UNEX_ACCESS_TOKEN", token)
            .output()
            .unwrap()
    })
    .await
    .unwrap()
}

fn printed(output: &std::process::Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).replace('\r', "")
}

#[tokio::test]
async fn sleepers_are_listed_authorized_run_now_and_revoked() {
    let (server, token, shutdown, registry, _directory) = start().await;
    let ctl = |args: Vec<&'static str>| {
        let (server, token) = (server.clone(), token.clone());
        async move { ai6ctl(&server, &token, &args).await }
    };

    let listed = printed(&ctl(vec!["sleeper", "list", "G"]).await);
    assert!(
        listed.contains("deps") && listed.contains("0 3 * * *"),
        "{listed}"
    );
    assert!(listed.contains("waiting"), "not authorized yet: {listed}");

    let refused = ctl(vec!["sleeper", "fire", "G", "deps"]).await;
    assert!(!refused.status.success());
    let reason = String::from_utf8_lossy(&refused.stderr);
    assert!(
        reason.contains("not authorized"),
        "the gateway's words: {reason}"
    );

    let authorized = printed(&ctl(vec!["sleeper", "authorize", "G", "deps"]).await);
    assert!(authorized.contains("authorized"), "{authorized}");
    assert!(printed(&ctl(vec!["sleeper", "list", "G"]).await).contains("authorized"));

    let fired = printed(&ctl(vec!["sleeper", "fire", "G", "deps"]).await);
    assert!(
        fired.contains("fired") && fired.contains("manual-"),
        "{fired}"
    );
    assert_eq!(registry.list_new().unwrap().len(), 1);

    // A standing Sleeper's Run in flight is named; superseding needs a Station that holds it.
    printed(&ctl(vec!["sleeper", "authorize", "G", "tidy"]).await);
    printed(&ctl(vec!["sleeper", "fire", "G", "tidy"]).await);
    // A manual window is labelled to the second; the same second is the same window.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let busy = ctl(vec!["sleeper", "fire", "G", "tidy"]).await;
    assert!(!busy.status.success());
    assert!(
        String::from_utf8_lossy(&busy.stderr).contains("in flight"),
        "{}",
        String::from_utf8_lossy(&busy.stderr)
    );
    let key = registry
        .list_new()
        .unwrap()
        .into_iter()
        .find(|brief| {
            brief
                .data
                .sleeper
                .as_ref()
                .is_some_and(|origin| origin.name == "tidy")
        })
        .unwrap()
        .key();
    registry
        .claim_with_lease(
            Some(&key),
            "station-01",
            Duration::from_secs(60),
            ai6::LeaseMeta::default(),
        )
        .unwrap()
        .unwrap();
    let waiting = printed(&ctl(vec!["sleeper", "fire", "G", "tidy", "--supersede"]).await);
    assert!(waiting.contains("waiting"), "{waiting}");

    let disabled = printed(&ctl(vec!["sleeper", "disable", "G", "deps"]).await);
    assert!(disabled.contains("disabled"), "{disabled}");
    assert!(printed(&ctl(vec!["sleeper", "list", "G"]).await).contains("no"));
    printed(&ctl(vec!["sleeper", "enable", "G", "deps"]).await);

    let revoked = printed(&ctl(vec!["sleeper", "revoke", "G", "deps"]).await);
    assert!(revoked.contains("revoked"), "{revoked}");
    assert!(printed(&ctl(vec!["sleeper", "list", "G"]).await).contains("waiting"));
    let _ = shutdown.send(());
}
