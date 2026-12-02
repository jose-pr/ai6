//! The suite every account provider is held to, run against this one directly and as the built Guatiao library the
//! Station loads.
#![allow(
    clippy::std_instead_of_core,
    clippy::std_instead_of_alloc,
    reason = "a test names what it uses from std"
)]

mod common;

use ai6_account_api_key::PROVIDER_ID;
use common::{fake, library, provider, stand_in};
use coqui_acp_api::AccountProvider;
use coqui_acp_api::contract::AccountContract;
use coqui_acp_api::guatiao::library::Registry;
use serde_json::json;

/// Kinds that sign no one in and offer no account of the program's own login.
fn contract() -> AccountContract {
    AccountContract::new("api-key-accounts")
        .logins(false)
        .program(true)
}

#[test]
fn the_provider_passes_the_account_provider_contract() {
    let (addr, _) = stand_in();
    let provider = provider(&format!("http://{addr}"));
    if let Err(failures) = contract().run(&provider) {
        panic!("{failures}");
    }
}

#[test]
fn the_built_library_passes_the_account_provider_contract() {
    let (addr, _) = stand_in();
    let endpoint = format!("http://{addr}");
    let mut registry = Registry::new("ai6-account-api-key-tests", "1.0");
    registry
        .load_file(&library())
        .expect("the library loads once cargo built it");
    let settings = coqui_acp_harness::provider::schema(&json!({
        "claude": {"executable": fake(), "usage_endpoint": endpoint},
        "codex": {"executable": fake(), "usage_endpoint": endpoint},
    }));
    let provider = registry
        .offer::<dyn AccountProvider>(PROVIDER_ID)
        .expect("the library offers it")
        .expect("its table is this kind")
        .instantiate(&settings)
        .expect("the settings are taken");
    let outcome = contract().run(&provider);
    drop(provider);
    drop(registry);
    if let Err(failures) = outcome {
        panic!("{failures}");
    }
}
