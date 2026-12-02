//! A Station scanning the built library serves each kind through it: the plugin host lists the provider, builds it
//! and has it read an account of each kind, which the Station's own code does when it asks for a key's usage.
#![allow(
    clippy::std_instead_of_core,
    clippy::std_instead_of_alloc,
    reason = "a test names what it uses from std"
)]

mod common;

use ai6::guatiao::ToValue as _;
use ai6::station::plugins::Plugins;
use ai6_account_api_key::{ApiKeySettings, PROVIDER_ID};
use common::{Heard, KINDS, fake, grant, profile, spawner, stand_in};
use coqui_acp_api::{AccountKeeper as _, AccountUsageQuery};

fn station() -> Plugins {
    Plugins::scan(&[profile().join("deps")])
}

#[test]
fn a_station_lists_the_provider_and_has_it_read_an_account_of_each_kind() {
    let (addr, seen) = stand_in();
    let endpoint = format!("http://{addr}");
    let plugins = station();
    assert!(
        plugins.scan_summary().failed.is_empty(),
        "{:?}",
        plugins.scan_summary()
    );
    assert!(
        plugins
            .account_providers()
            .iter()
            .any(|provider| provider.id == PROVIDER_ID && provider.unavailable.is_none()),
        "the provider is one of the Station's account providers: {:?}",
        plugins.scan_summary()
    );
    let mut settings = ApiKeySettings::default();
    settings.claude.executable = fake();
    settings.claude.usage_endpoint = Some(endpoint.clone());
    settings.codex.executable = fake();
    settings.codex.usage_endpoint = Some(endpoint);
    let settings = settings.to_value().expect("settings are values");
    let provider = plugins
        .account_provider(PROVIDER_ID, Some(&settings))
        .expect("the Station builds the provider it loaded");
    let dir = tempfile::tempdir().unwrap();
    for (kind, credential) in KINDS {
        let usage = provider
            .usage(
                AccountUsageQuery::new(grant(kind, credential, dir.path())),
                spawner(dir.path()),
                Heard::default().into_object(),
            )
            .unwrap_or_else(|error| panic!("{kind}: {error:?}"));
        assert!(usage.supported && !usage.buckets.is_empty(), "{kind}");
    }
    assert_eq!(
        seen.lock().unwrap().len(),
        KINDS.len(),
        "each kind was read at the stand-in's endpoint"
    );
}
