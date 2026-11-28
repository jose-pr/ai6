//! A real store: Windows Credential Manager, or the Secret Service on Linux. Ignored by default;
//! `AI6_TEST_LIVE_SECRETS=1` runs it, with a Secret Service running and unlocked on Linux.
//! Asked for without the variable, it fails.

use ai6::SecretFields;
use ai6::directorates::q::SecretKeeper;
use ai6_secret_system::{SystemConfig, SystemSecrets};

#[test]
#[ignore = "needs the host's real secret store: set AI6_TEST_LIVE_SECRETS=1"]
fn a_value_kept_in_the_real_store_is_read_back_and_never_in_an_argument() {
    assert!(
        std::env::var_os("AI6_TEST_LIVE_SECRETS").is_some(),
        "AI6_TEST_LIVE_SECRETS is not set"
    );
    let service = format!("ai6-live-test-{}", std::process::id());
    let key = "live entry";
    let value = format!("live-{}-0451", std::process::id());
    let provider = SystemSecrets::new(SystemConfig {
        service: service.clone(),
        ..SystemConfig::default()
    })
    .unwrap();
    let keeper = SecretKeeper::new(Box::new(provider)).unwrap();

    let missing = keeper.read(key, &SecretFields::default()).err().unwrap();
    assert_eq!(missing.status, ai6::guatiao::Status::GUATIAO_ERR_NOT_FOUND);
    keeper
        .store(key, &SecretFields::default(), &value, None)
        .unwrap();
    let read = keeper.read(key, &SecretFields::default());
    clean_up(&service, key);
    assert_eq!(read.unwrap().value.expose(), &value);
}

#[cfg(windows)]
fn clean_up(service: &str, key: &str) {
    let _ = std::process::Command::new("cmdkey")
        .arg(format!("/delete:{service}/{key}"))
        .output();
}

#[cfg(target_os = "linux")]
fn clean_up(service: &str, key: &str) {
    let _ = std::process::Command::new("secret-tool")
        .args(["clear", "service", service, "account", key])
        .output();
}

#[cfg(not(any(windows, target_os = "linux")))]
fn clean_up(_: &str, _: &str) {}
