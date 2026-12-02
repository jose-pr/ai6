//! The key is handed over sealed for one call and is in no answer, error, log line, argument or `Debug` of the provider.
#![allow(
    clippy::std_instead_of_core,
    clippy::std_instead_of_alloc,
    reason = "a test names what it uses from std"
)]

mod common;

use std::fmt::{Debug, Write as _};
use std::sync::{Arc, Mutex};

use common::{CANARY, Heard, KINDS, grant, provider, spawner, stand_in};
use coqui_acp_api::AccountKeeper as _;
use coqui_acp_api::guatiao::Status;
use coqui_acp_api::guatiao::library::ProviderError;
use coqui_acp_api::{
    AccountGrant, AccountModelsQuery, AccountProvider, AccountUsageQuery, Credentials, Environment,
    LoginAnswer, LoginForm, LoginPrompter, LoginRequest, OpenUrl, RenewRequest, SignedInQuery,
    WatchRequest,
};

/// Every tracing event and span of the process, as text.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<String>>>);

struct Text(String);

impl tracing::field::Visit for Text {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn Debug) {
        let _ = write!(self.0, "{}={value:?} ", field.name());
    }
}

impl tracing::Subscriber for Captured {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, attributes: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        let mut text = Text(attributes.metadata().name().to_owned());
        attributes.record(&mut text);
        self.0.lock().unwrap().push(text.0);
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        let mut text = Text(event.metadata().target().to_owned());
        event.record(&mut text);
        self.0.lock().unwrap().push(text.0);
    }

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

/// An answer as text, an error's message and status included: its `Debug` alone may leave them out.
fn said<T: Debug>(answer: &Result<T, ProviderError>) -> String {
    match answer {
        Ok(value) => format!("ok {value:?}"),
        Err(error) => format!("{:?} {} {error:?}", error.status, error.message()),
    }
}

#[test]
fn the_key_is_in_no_answer_error_log_or_argument() {
    let logged = Captured::default();
    tracing::subscriber::set_global_default(logged.clone()).expect("the only subscriber");
    tracing::info!("the capture works");

    let (addr, requests) = stand_in();
    let endpoint = format!("http://{addr}");
    let dir = tempfile::tempdir().unwrap();
    let program_log = dir.path().join("programs.log");
    let provider = provider(&endpoint);
    let mut everything = vec![format!("{provider:?}")];
    let mut homes = Vec::new();

    for (kind, credential) in KINDS {
        // Kept until the end: what the programs wrote there is read after the calls.
        homes.push(tempfile::tempdir_in(dir.path()).unwrap());
        let home = homes.last().unwrap();
        let mut environment = Environment::new();
        environment.insert("FAKE_HARNESS_LOG", program_log.to_string_lossy());
        let accounts: Vec<(&str, AccountGrant)> = vec![
            ("the account", grant(kind, credential, home.path())),
            // A key under a name the kind does not take, and no key at all: refused, and the refusal does not quote it.
            ("a wrong credential", grant(kind, "token", home.path())),
            (
                "no credential",
                AccountGrant::new("acct", kind).state_dir(home.path().to_string_lossy()),
            ),
            (
                "a second credential",
                grant(kind, credential, home.path()).credentials(Credentials::from_iter([
                    (credential, CANARY),
                    ("extra", CANARY),
                ])),
            ),
        ];
        for (what, account) in accounts {
            let label = format!("{kind}, {what}");
            let keeper = || Heard::default().into_object();
            everything.push(format!(
                "{label} provides: {}",
                said(&provider.provides(account.reference()))
            ));
            everything.push(format!(
                "{label} usage: {}",
                said(&provider.usage(
                    AccountUsageQuery::new(account.clone()),
                    spawner(home.path()),
                    keeper()
                ))
            ));
            everything.push(format!(
                "{label} models: {}",
                said(&provider.models(
                    AccountModelsQuery::new(account.clone()).environment(environment.clone()),
                    spawner(home.path()),
                    keeper()
                ))
            ));
            everything.push(format!(
                "{label} renew: {}",
                said(&provider.renew(RenewRequest::new(account.clone()), spawner(home.path())))
            ));
            everything.push(format!(
                "{label} watch: {}",
                said(
                    &provider
                        .watch(
                            WatchRequest::new(account.clone()),
                            spawner(home.path()),
                            keeper()
                        )
                        .map(|_| ())
                )
            ));
        }
        everything.push(format!(
            "login: {}",
            said(&provider.login(
                LoginRequest::new("api-key", home.path().to_string_lossy()),
                spawner(home.path()),
                Mute.into_object(),
            ))
        ));
        everything.push(format!(
            "signed in: {}",
            said(&provider.signed_in(SignedInQuery::new().environment(environment)))
        ));
    }

    for (at, text) in everything.iter().enumerate() {
        assert!(
            !text.contains(CANARY),
            "answer {at} carries the key: {text}"
        );
    }
    let log = logged.0.lock().unwrap().clone();
    assert!(log.iter().any(|line| line.contains("the capture works")));
    for line in &log {
        assert!(!line.contains(CANARY), "a log line carries the key: {line}");
    }
    // The programs were run, and the key was on no command line and in no variable name.
    let mut programs = std::fs::read_to_string(&program_log).expect("the stand-in program ran");
    for home in std::fs::read_dir(dir.path()).unwrap().flatten() {
        programs +=
            &std::fs::read_to_string(home.path().join("fake-harness.log")).unwrap_or_default();
    }
    assert!(programs.contains("--with-api-key"), "{programs}");
    assert!(!programs.contains(CANARY), "{programs}");

    // It went where it belongs: to the account's own endpoint, and to Codex's own file.
    let requests = requests.lock().unwrap().join("\n");
    assert!(
        requests.contains(CANARY),
        "the rate-limit read was sent the key"
    );
    let saved: Vec<String> = std::fs::read_dir(dir.path())
        .unwrap()
        .flatten()
        .filter_map(|home| std::fs::read_to_string(home.path().join("auth.json")).ok())
        .collect();
    assert!(
        saved.iter().any(|text| text.contains(CANARY)),
        "Codex's own file holds the key"
    );
}

/// A prompter nobody answers through: the provider signs no one in, so it is never asked.
struct Mute;

impl LoginPrompter for Mute {
    fn say(&self, _: &str) -> Result<(), ProviderError> {
        Ok(())
    }

    fn open_url(&self, _: OpenUrl) -> Result<(), ProviderError> {
        Ok(())
    }

    fn ask(&self, _: LoginForm) -> Result<LoginAnswer, ProviderError> {
        Err(ProviderError::new(
            Status::GUATIAO_ERR_GONE,
            "nobody answers",
        ))
    }

    fn cancelled(&self) -> Result<bool, ProviderError> {
        Ok(false)
    }
}
