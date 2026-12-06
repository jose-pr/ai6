//! The built library beside a Station: it scans without a refusal, and its typed settings refuse what they do not
//! have without quoting it.
#![allow(
    clippy::std_instead_of_core,
    clippy::std_instead_of_alloc,
    reason = "a test names what it uses from std"
)]

mod common;

use ai6::station::plugins::Plugins;
use ai6_account_api_key::PROVIDER_ID;
use common::library;
use coqui_acp_api::AccountProvider;
use coqui_acp_api::guatiao::library::Registry;
use serde_json::json;

#[test]
fn a_station_scanning_the_library_finds_nothing_to_refuse() {
    let deps = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .to_owned();
    let plugins = Plugins::scan(&[deps]);
    assert!(
        plugins.scan_summary().failed.is_empty(),
        "{:?}",
        plugins.scan_summary()
    );
}

#[test]
fn a_setting_it_does_not_have_is_refused_and_the_message_does_not_quote_it() {
    let mut registry = Registry::new("ai6-account-api-key-tests", "1.0");
    registry
        .load_file(&library())
        .expect("the library loads once cargo built it");
    let table = registry
        .offer::<dyn AccountProvider>(PROVIDER_ID)
        .expect("the library offers it")
        .expect("its table is this kind");
    let planted = "planted-0451-value";
    for settings in [
        json!({"api_key": planted}),
        json!({"claude": {"executable": 7, "token": planted}}),
    ] {
        let refused = table
            .instantiate(&coqui_acp_harness::provider::schema(&settings))
            .expect_err("an unknown or mistyped setting is refused");
        assert!(!format!("{refused:?} {refused}").contains(planted));
    }
    assert!(
        table
            .instantiate(&coqui_acp_harness::provider::schema(&json!({})))
            .is_ok(),
        "every setting has a default"
    );
}
