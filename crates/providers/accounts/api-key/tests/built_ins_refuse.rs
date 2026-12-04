//! The built-in account providers of Claude Code and Codex no longer serve the three key kinds, so this provider is
//! the only one that does: each kind is listed as the harnesses' catalogs describe it, and every call the built-ins
//! refuse is answered here.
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
    AccountGrant, AccountModelsQuery, AccountProvider, AccountUsageQuery, RenewRequest,
    WatchRequest,
};
use coqui_acp_claude::{AccountSettings as ClaudeSettings, ClaudeAccounts};
use coqui_acp_codex::{AccountSettings as CodexSettings, CodexAccounts};

/// The built-in provider of the harness a kind belongs to.
fn built_in(kind: &str) -> Box<dyn AccountProvider> {
    if kind.starts_with("codex") {
        Box::new(CodexAccounts::new(CodexSettings {
            executable: fake(),
            ..CodexSettings::default()
        }))
    } else {
        Box::new(ClaudeAccounts::new(ClaudeSettings {
            executable: fake(),
            ..ClaudeSettings::default()
        }))
    }
}

fn status<T>(answer: Result<T, coqui_acp_api::guatiao::library::ProviderError>) -> Status {
    answer.err().expect("it refused").status
}

#[test]
fn every_kind_this_provider_lists_says_it_is_a_key() {
    let ours = offer();
    assert_eq!(ours.kinds.len(), KINDS.len());
    for kind in &ours.kinds {
        assert!(kind.key, "{} is read by its key's headers", kind.id);
    }
}

#[test]
fn the_built_ins_list_none_of_the_kinds_and_this_provider_lists_them_as_the_catalogs_do() {
    let ours = offer();
    assert_eq!(
        ours.kinds
            .iter()
            .map(|kind| kind.id.as_str())
            .collect::<Vec<_>>(),
        KINDS
    );
    for (kind, _) in WITH_CREDENTIAL {
        let old = built_in(kind).offers().expect("offers");
        assert!(old.kind(kind).is_none(), "{kind}");
        assert!(!old.usage.iter().any(|id| id == kind), "{kind}");
        assert!(ours.usage.iter().any(|id| id == kind), "{kind}");
        let catalog = if kind.starts_with("codex") {
            coqui_acp_codex::accounts::catalog()
        } else {
            coqui_acp_claude::accounts::catalog()
        };
        assert!(
            catalog.kind(kind).is_some(),
            "{kind}: the harness still applies it"
        );
    }
    assert!(ours.logins.is_empty());
    assert!(!ours.local);
}

#[test]
fn every_call_a_built_in_refuses_for_a_key_kind_is_answered_here() {
    let (addr, _) = stand_in();
    let endpoint = format!("http://{addr}");
    let dir = tempfile::tempdir().unwrap();
    let new = provider(&endpoint);
    let bad = Status::GUATIAO_ERR_BAD_VALUE;
    for (kind, credential) in WITH_CREDENTIAL {
        let account = grant(kind, credential, dir.path());
        let old = built_in(kind);
        assert_eq!(status(old.provides(account.reference())), bad, "{kind}");
        assert!(
            !new.provides(account.reference())
                .expect("provides")
                .is_empty(),
            "{kind}"
        );
        assert_eq!(
            status(old.usage(
                AccountUsageQuery::new(account.clone()),
                spawner(dir.path()),
                Heard::default().into_object()
            )),
            bad,
            "{kind}"
        );
        let usage = new
            .usage(
                AccountUsageQuery::new(account.clone()),
                spawner(dir.path()),
                Heard::default().into_object(),
            )
            .expect("read");
        assert!(usage.supported && !usage.buckets.is_empty(), "{kind}");
        assert_eq!(
            status(old.models(
                AccountModelsQuery::new(account.clone()),
                spawner(dir.path()),
                Heard::default().into_object()
            )),
            bad,
            "{kind}"
        );
        assert!(
            !new.models(
                AccountModelsQuery::new(account.clone()),
                spawner(dir.path()),
                Heard::default().into_object(),
            )
            .expect("answered")
            .known,
            "{kind}: the stand-in runs no session, so the models could not be listed"
        );
        assert_eq!(
            status(old.renew(RenewRequest::new(account.clone()), spawner(dir.path()))),
            bad,
            "{kind}"
        );
        assert_eq!(
            status(new.renew(RenewRequest::new(account.clone()), spawner(dir.path()))),
            Status::GUATIAO_ERR_UNSUPPORTED,
            "{kind}"
        );
        assert_eq!(
            status(new.watch(
                WatchRequest::new(account),
                spawner(dir.path()),
                Heard::default().into_object()
            )),
            Status::GUATIAO_ERR_UNSUPPORTED,
            "{kind}"
        );
    }
}

#[test]
fn a_kind_the_provider_does_not_serve_is_refused_by_every_call() {
    let dir = tempfile::tempdir().unwrap();
    let new = ApiKeyAccounts::new(ai6_account_api_key::ApiKeySettings::default());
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
