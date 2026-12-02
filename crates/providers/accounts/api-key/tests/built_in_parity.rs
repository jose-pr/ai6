//! An account of each kind, made before this provider existed, is served by it as it is by the built-in providers of
//! Claude Code and Codex, which still list the kinds at the revision of coqui-acp the workspace pins.
#![allow(
    clippy::std_instead_of_core,
    clippy::std_instead_of_alloc,
    reason = "a test names what it uses from std"
)]

mod common;

use ai6_account_api_key::{ApiKeyAccounts, KINDS, offer};
use common::{Heard, KINDS as WITH_CREDENTIAL, fake, grant, provider, spawner, stand_in};
use coqui_acp_api::AccountKeeper as _;
use coqui_acp_api::guatiao::Status;
use coqui_acp_api::{
    AccountGrant, AccountModelsQuery, AccountProvider, AccountUsage, AccountUsageQuery,
    RenewRequest, WatchRequest,
};
use coqui_acp_claude::{AccountSettings as ClaudeSettings, ClaudeAccounts};
use coqui_acp_codex::{AccountSettings as CodexSettings, CodexAccounts};

/// The built-in provider of the harness a kind belongs to, set to the same program and endpoint.
fn built_in(kind: &str, endpoint: &str) -> Box<dyn AccountProvider> {
    if kind.starts_with("codex") {
        Box::new(CodexAccounts::new(CodexSettings {
            executable: fake(),
            usage_endpoint: Some(endpoint.to_owned()),
            ..CodexSettings::default()
        }))
    } else {
        Box::new(ClaudeAccounts::new(ClaudeSettings {
            executable: fake(),
            usage_endpoint: Some(endpoint.to_owned()),
            ..ClaudeSettings::default()
        }))
    }
}

/// A report as text, with the times a read was made at taken out: the two reads are seconds apart.
fn shape(mut usage: AccountUsage) -> String {
    usage.observed_at = 0;
    for bucket in &mut usage.buckets {
        bucket.observed_at = 0;
    }
    format!("{usage:?}")
}

fn status<T>(answer: Result<T, coqui_acp_api::guatiao::library::ProviderError>) -> Status {
    answer.err().expect("it refused").status
}

#[test]
fn each_kind_is_listed_as_the_built_in_provider_lists_it() {
    let ours = offer();
    assert_eq!(
        ours.kinds
            .iter()
            .map(|kind| kind.id.as_str())
            .collect::<Vec<_>>(),
        KINDS
    );
    for (kind, _) in WITH_CREDENTIAL {
        let old = built_in(kind, "http://endpoint.invalid")
            .offers()
            .expect("offers");
        assert_eq!(
            ours.kind(kind).expect("listed"),
            old.kind(kind).expect("the built-in lists it"),
            "{kind}"
        );
        assert!(old.usage.iter().any(|id| id == kind), "{kind}");
        assert!(ours.usage.iter().any(|id| id == kind), "{kind}");
    }
    assert!(ours.logins.is_empty());
    assert!(!ours.local);
}

#[test]
fn an_account_of_each_kind_provides_the_standards_the_built_in_says() {
    let dir = tempfile::tempdir().unwrap();
    let new = ApiKeyAccounts::new(ai6_account_api_key::ApiKeySettings::default());
    for (kind, credential) in WITH_CREDENTIAL {
        let reference = grant(kind, credential, dir.path()).reference();
        let old = built_in(kind, "http://endpoint.invalid");
        let mine = new.provides(reference.clone()).expect("provides");
        assert!(!mine.is_empty(), "{kind}");
        assert_eq!(
            mine,
            old.provides(reference).expect("the built-in"),
            "{kind}"
        );
    }
}

#[test]
fn an_account_of_each_kind_reads_the_same_usage() {
    let (addr, _) = stand_in();
    let endpoint = format!("http://{addr}");
    let dir = tempfile::tempdir().unwrap();
    let new = provider(&endpoint);
    for (kind, credential) in WITH_CREDENTIAL {
        let account = grant(kind, credential, dir.path());
        let ask = |provider: &dyn AccountProvider| {
            provider
                .usage(
                    AccountUsageQuery::new(account.clone()),
                    spawner(dir.path()),
                    Heard::default().into_object(),
                )
                .expect("read")
        };
        let mine = ask(&new);
        assert!(mine.supported, "{kind}");
        assert!(!mine.buckets.is_empty(), "{kind}");
        assert_eq!(mine.account.as_deref(), Some("acct"));
        assert_eq!(
            shape(mine),
            shape(ask(built_in(kind, &endpoint).as_ref())),
            "{kind}"
        );
    }
}

#[test]
fn an_account_of_each_kind_lists_the_models_the_built_in_lists() {
    let dir = tempfile::tempdir().unwrap();
    let new = provider("http://endpoint.invalid");
    for (kind, credential) in WITH_CREDENTIAL {
        // The stand-in runs no session, so both answer that the models could not be listed, and why.
        let ask = |provider: &dyn AccountProvider| {
            let home = tempfile::tempdir_in(dir.path()).unwrap();
            provider
                .models(
                    AccountModelsQuery::new(grant(kind, credential, home.path())),
                    spawner(home.path()),
                    Heard::default().into_object(),
                )
                .expect("answered")
        };
        // Whether the stand-in's exit is seen before or after Codex's `initialize` is a race, so a
        // "refused initialize: " that only one of the two answers carries is no difference.
        let said = |listing: &dyn core::fmt::Debug| {
            format!("{listing:?}").replace("refused initialize: ", "")
        };
        let mine = ask(&new);
        assert!(!mine.known, "{kind}: {mine:?}");
        assert_eq!(
            said(&mine),
            said(&ask(built_in(kind, "http://endpoint.invalid").as_ref())),
            "{kind}"
        );
    }
}

#[test]
fn renewing_and_watching_a_key_are_refused_as_the_built_in_refuses_them() {
    let dir = tempfile::tempdir().unwrap();
    let new = provider("http://endpoint.invalid");
    for (kind, credential) in WITH_CREDENTIAL {
        let account = grant(kind, credential, dir.path());
        let old = built_in(kind, "http://endpoint.invalid");
        let renew = |provider: &dyn AccountProvider| {
            status(provider.renew(RenewRequest::new(account.clone()), spawner(dir.path())))
        };
        let watch = |provider: &dyn AccountProvider| {
            status(provider.watch(
                WatchRequest::new(account.clone()),
                spawner(dir.path()),
                Heard::default().into_object(),
            ))
        };
        assert_eq!(renew(&new), Status::GUATIAO_ERR_UNSUPPORTED, "{kind}");
        assert_eq!(renew(&new), renew(old.as_ref()), "{kind}");
        assert_eq!(watch(&new), Status::GUATIAO_ERR_UNSUPPORTED, "{kind}");
        assert_eq!(watch(&new), watch(old.as_ref()), "{kind}");
    }
}

#[test]
fn a_kind_the_provider_does_not_serve_is_refused_by_every_call() {
    let dir = tempfile::tempdir().unwrap();
    let new = provider("http://endpoint.invalid");
    for kind in [
        "claude-login",
        "claude-oauth-token",
        "codex-chatgpt",
        "codex-access-token",
        "harness-login",
        "no-such-kind",
    ] {
        let account: AccountGrant = grant(kind, "api_key", dir.path());
        let bad = Status::GUATIAO_ERR_BAD_VALUE;
        assert_eq!(status(new.provides(account.reference())), bad, "{kind}");
        assert_eq!(
            status(new.usage(
                AccountUsageQuery::new(account.clone()),
                spawner(dir.path()),
                Heard::default().into_object()
            )),
            bad,
            "{kind}"
        );
        assert_eq!(
            status(new.models(
                AccountModelsQuery::new(account.clone()),
                spawner(dir.path()),
                Heard::default().into_object()
            )),
            bad,
            "{kind}"
        );
        assert_eq!(
            status(new.renew(RenewRequest::new(account.clone()), spawner(dir.path()))),
            bad,
            "{kind}"
        );
        assert_eq!(
            status(new.watch(
                WatchRequest::new(account),
                spawner(dir.path()),
                Heard::default().into_object()
            )),
            bad,
            "{kind}"
        );
    }
}
