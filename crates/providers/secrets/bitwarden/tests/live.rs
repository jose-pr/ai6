//! A real vault through the real `bw`: a Vaultwarden (or Bitwarden) account made for the test.
//! Ignored by default; `AI6_TEST_LIVE_SECRETS=1` runs it with the settings below. Asked for
//! without them, it fails. Never point it at a vault that holds anything real.
//!
//! - `AI6_TEST_BW_SERVER`: the server address.
//! - `AI6_TEST_BW_DATA_DIR`: an empty directory for the CLI's state.
//! - `AI6_TEST_BW_CLIENT_ID`, `AI6_TEST_BW_CLIENT_SECRET`, `AI6_TEST_BW_PASSWORD`: the test
//!   account's API key and master password.
//! - `AI6_TEST_BW_ITEM` and `AI6_TEST_BW_EXPECT`: an item of that vault and its password.
//! - `AI6_TEST_BW_HTTP=1` when the server address is `http`.

use ai6::SecretFields;
use ai6::directorates::q::SecretKeeper;
use ai6::guatiao::Secret;
use ai6_secret_bitwarden::{Bitwarden, BitwardenConfig};

fn need(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"))
}

#[test]
#[ignore = "needs a test vault: set AI6_TEST_LIVE_SECRETS=1 and the AI6_TEST_BW_* settings"]
fn an_item_of_a_real_vault_is_read_through_the_cli() {
    assert!(
        std::env::var_os("AI6_TEST_LIVE_SECRETS").is_some(),
        "AI6_TEST_LIVE_SECRETS is not set"
    );
    let config = BitwardenConfig {
        server: Some(need("AI6_TEST_BW_SERVER")),
        allow_http: std::env::var_os("AI6_TEST_BW_HTTP").is_some(),
        data_dir: Some(need("AI6_TEST_BW_DATA_DIR").into()),
        client_id: Some(need("AI6_TEST_BW_CLIENT_ID")),
        client_secret: Some(Secret::new(need("AI6_TEST_BW_CLIENT_SECRET"))),
        password: Some(Secret::new(need("AI6_TEST_BW_PASSWORD"))),
        ..BitwardenConfig::default()
    };
    let keeper = SecretKeeper::new(Box::new(Bitwarden::new(config).unwrap())).unwrap();
    let read = keeper
        .read(&need("AI6_TEST_BW_ITEM"), &SecretFields::default())
        .map(|read| read.value.expose().clone());
    assert_eq!(read.unwrap(), need("AI6_TEST_BW_EXPECT"));
}
