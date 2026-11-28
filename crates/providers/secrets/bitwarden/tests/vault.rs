//! The provider over a fake `bw` that keeps a small vault: the calls it makes, where each
//! credential travels, what a read returns and what no error or `Debug` may hold.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use ai6::SecretFields;
use ai6::directorates::q::SecretKeeper;
use ai6::guatiao::library::ProviderError;
use ai6::guatiao::{Secret, Status};
use ai6_secret_bitwarden::{Bitwarden, BitwardenConfig, Call, Outcome, RunError, Runner};
use serde_json::json;
use zeroize::Zeroizing;

const SESSION: &str = "planted-session-0451";
const MASTER: &str = "planted-master-0451";
const CLIENT_SECRET: &str = "planted-client-secret-0451";
const ITEM_PASSWORD: &str = "planted-item-password-0451";
const ITEM_NOTE: &str = "planted-item-note-0451";
const CUSTOM: &str = "planted-custom-0451";
const ALL: [&str; 6] = [
    SESSION,
    MASTER,
    CLIENT_SECRET,
    ITEM_PASSWORD,
    ITEM_NOTE,
    CUSTOM,
];

#[derive(Default)]
struct Vault {
    server: Option<String>,
    logged_in: bool,
    valid_sessions: BTreeSet<String>,
    issued: u32,
    /// Every call, its arguments and the names (not the values) of its variables.
    calls: Vec<(Vec<String>, Vec<String>)>,
    /// Every value any call carried in a variable.
    carried: Vec<String>,
}

struct FakeBw {
    vault: Mutex<Vault>,
}

impl FakeBw {
    fn new(server: Option<&str>, logged_in: bool) -> Arc<Self> {
        let mut vault = Vault {
            server: server.map(str::to_owned),
            logged_in,
            ..Vault::default()
        };
        vault.valid_sessions.insert(SESSION.to_owned());
        Arc::new(Self {
            vault: Mutex::new(vault),
        })
    }

    fn calls(&self) -> Vec<Vec<String>> {
        self.vault
            .lock()
            .unwrap()
            .calls
            .iter()
            .map(|(a, _)| a.clone())
            .collect()
    }

    fn count(&self, verb: &str) -> usize {
        self.calls().iter().filter(|args| args[0] == verb).count()
    }

    fn expire_sessions(&self) {
        self.vault.lock().unwrap().valid_sessions.clear();
    }
}

fn answer(ok: bool, stdout: &str, stderr: &str) -> Result<Outcome, RunError> {
    Ok(Outcome {
        ok,
        stdout: Zeroizing::new(stdout.as_bytes().to_vec()),
        stderr: Zeroizing::new(stderr.as_bytes().to_vec()),
    })
}

fn item(id: &str, name: &str) -> serde_json::Value {
    json!({
        "id": id, "name": name, "type": 1,
        "notes": ITEM_NOTE,
        "login": {
            "username": "ai6-bot",
            "password": ITEM_PASSWORD,
            "totp": null,
            "uris": [{ "uri": "https://forge.example" }]
        },
        "fields": [{ "name": "Token", "value": CUSTOM, "type": 1 }]
    })
}

impl Runner for FakeBw {
    fn run(&self, call: &Call) -> Result<Outcome, RunError> {
        let mut vault = self.vault.lock().unwrap();
        let env = |name: &str| {
            call.env
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.as_str().to_owned())
        };
        for (_, value) in &call.env {
            vault.carried.push(value.as_str().to_owned());
        }
        vault.calls.push((
            call.args.clone(),
            call.env.iter().map(|(n, _)| n.clone()).collect(),
        ));
        let args: Vec<&str> = call.args.iter().map(String::as_str).collect();
        match args.as_slice() {
            ["status", ..] => {
                let status = if vault.logged_in {
                    "locked"
                } else {
                    "unauthenticated"
                };
                answer(
                    true,
                    &json!({"serverUrl": vault.server, "status": status}).to_string(),
                    "",
                )
            }
            ["config", "server", url, ..] => {
                if vault.logged_in {
                    return answer(false, "", "Logout required before server config update.");
                }
                vault.server = Some((*url).to_owned());
                answer(true, "", "")
            }
            ["login", "--apikey", ..] => {
                if env("BW_CLIENTID").as_deref() == Some("user.test")
                    && env("BW_CLIENTSECRET").as_deref() == Some(CLIENT_SECRET)
                {
                    vault.logged_in = true;
                    answer(true, "", "")
                } else {
                    answer(false, "", "Invalid API Key")
                }
            }
            ["unlock", "--passwordenv", "BW_PASSWORD", "--raw", ..] => {
                if vault.logged_in && env("BW_PASSWORD").as_deref() == Some(MASTER) {
                    vault.issued += 1;
                    let session = format!("issued-session-{}-0451", vault.issued);
                    vault.valid_sessions.insert(session.clone());
                    answer(true, &format!("{session}\n"), "")
                } else {
                    answer(false, "", "Invalid master password.")
                }
            }
            ["get", "item", key, ..] => {
                let valid = env("BW_SESSION").is_some_and(|s| vault.valid_sessions.contains(&s));
                if !valid {
                    return answer(false, "", "Vault is locked.");
                }
                let items = [
                    item("id-forge", "forge"),
                    item("id-a", "twin"),
                    item("id-b", "twin"),
                ];
                let found: Vec<_> = items
                    .iter()
                    .filter(|i| i["name"] == *key || i["id"] == *key)
                    .collect();
                match found.as_slice() {
                    [] => answer(false, "", "Not found."),
                    [one] => answer(true, &one.to_string(), ""),
                    _ => answer(false, "", "More than one result was found."),
                }
            }
            other => panic!("an unexpected call: {other:?}"),
        }
    }
}

fn session_config() -> BitwardenConfig {
    BitwardenConfig {
        session: Some(Secret::new(SESSION.to_owned())),
        ..BitwardenConfig::default()
    }
}

fn unlock_config() -> BitwardenConfig {
    BitwardenConfig {
        password: Some(Secret::new(MASTER.to_owned())),
        client_id: Some("user.test".to_owned()),
        client_secret: Some(Secret::new(CLIENT_SECRET.to_owned())),
        ..BitwardenConfig::default()
    }
}

fn keeper(config: BitwardenConfig, bw: &Arc<FakeBw>) -> SecretKeeper {
    SecretKeeper::new(Box::new(
        Bitwarden::with_runner(config, bw.clone()).unwrap(),
    ))
    .unwrap()
}

fn fields(field: &str) -> SecretFields {
    let mut map = serde_json::Map::new();
    map.insert("field".to_owned(), field.into());
    SecretFields::new(map)
}

fn read(keeper: &SecretKeeper, key: &str, fields: &SecretFields) -> Result<String, ProviderError> {
    keeper
        .read(key, fields)
        .map(|read| read.value.expose().clone())
}

fn nothing_planted_in(text: &str) {
    for planted in ALL {
        assert!(!text.contains(planted), "{planted} is in {text}");
    }
}

fn no_secret_in_an_argument(bw: &FakeBw) {
    for args in bw.calls() {
        for arg in &args {
            nothing_planted_in(arg);
        }
    }
}

#[test]
fn the_default_field_is_the_password_and_a_session_is_read_from_the_instance() {
    let bw = FakeBw::new(None, true);
    let keeper = keeper(session_config(), &bw);
    assert_eq!(
        read(&keeper, "forge", &SecretFields::default()).unwrap(),
        ITEM_PASSWORD
    );
    // A session needs neither a status check nor an unlock.
    assert_eq!(
        bw.calls(),
        vec![vec!["get", "item", "forge", "--nointeraction"]]
    );
    no_secret_in_an_argument(&bw);
}

#[test]
fn each_field_of_an_item_can_be_named() {
    let bw = FakeBw::new(None, true);
    let keeper = keeper(session_config(), &bw);
    for (field, expected) in [
        ("password", ITEM_PASSWORD),
        ("username", "ai6-bot"),
        ("notes", ITEM_NOTE),
        ("uri", "https://forge.example"),
        ("custom:Token", CUSTOM),
    ] {
        assert_eq!(
            read(&keeper, "id-forge", &fields(field)).unwrap(),
            expected,
            "{field}"
        );
    }
    let no_totp = read(&keeper, "forge", &fields("totp")).unwrap_err();
    assert_eq!(no_totp.status, Status::GUATIAO_ERR_NOT_FOUND);
    let no_custom = read(&keeper, "forge", &fields("custom:Absent")).unwrap_err();
    assert_eq!(no_custom.status, Status::GUATIAO_ERR_NOT_FOUND);
    let unknown = read(&keeper, "forge", &fields("card")).unwrap_err();
    assert_eq!(unknown.status, Status::GUATIAO_ERR_BAD_VALUE);
}

#[test]
fn an_unknown_item_and_an_ambiguous_name_are_told_apart() {
    let bw = FakeBw::new(None, true);
    let keeper = keeper(session_config(), &bw);
    let missing = read(&keeper, "absent", &SecretFields::default()).unwrap_err();
    assert_eq!(missing.status, Status::GUATIAO_ERR_NOT_FOUND);
    let twin = read(&keeper, "twin", &SecretFields::default()).unwrap_err();
    assert_eq!(twin.status, Status::GUATIAO_ERR_BAD_VALUE);
    assert!(twin.message.to_string().contains("ID"));
    assert_eq!(
        read(&keeper, "id-a", &SecretFields::default()).unwrap(),
        ITEM_PASSWORD
    );
}

#[test]
fn an_api_key_logs_in_once_and_the_password_unlocks_once_for_many_reads() {
    let bw = FakeBw::new(None, false);
    let keeper = keeper(unlock_config(), &bw);
    for _ in 0..3 {
        assert_eq!(
            read(&keeper, "forge", &SecretFields::default()).unwrap(),
            ITEM_PASSWORD
        );
    }
    assert_eq!(bw.count("login"), 1);
    assert_eq!(bw.count("unlock"), 1);
    assert_eq!(bw.count("get"), 3);
    no_secret_in_an_argument(&bw);
    // The credentials travelled in the environment, under the names `bw` reads.
    let vault = bw.vault.lock().unwrap();
    for planted in [MASTER, CLIENT_SECRET] {
        assert!(vault.carried.iter().any(|value| value == planted));
    }
    let named: Vec<&str> = vault
        .calls
        .iter()
        .flat_map(|(_, names)| names.iter().map(String::as_str))
        .collect();
    for name in [
        "BW_PASSWORD",
        "BW_CLIENTID",
        "BW_CLIENTSECRET",
        "BW_SESSION",
    ] {
        assert!(named.contains(&name), "{name}");
    }
}

#[test]
fn a_session_that_lapsed_is_replaced_once_and_the_read_goes_on() {
    let bw = FakeBw::new(None, false);
    let keeper = keeper(unlock_config(), &bw);
    read(&keeper, "forge", &SecretFields::default()).unwrap();
    bw.expire_sessions();
    assert_eq!(
        read(&keeper, "forge", &SecretFields::default()).unwrap(),
        ITEM_PASSWORD
    );
    assert_eq!(bw.count("unlock"), 2);
    // A name that is not there is no reason to unlock again.
    let before = bw.count("unlock");
    let missing = read(&keeper, "absent", &SecretFields::default()).unwrap_err();
    assert_eq!(missing.status, Status::GUATIAO_ERR_NOT_FOUND);
    assert_eq!(bw.count("unlock"), before);
}

#[test]
fn a_wrong_master_password_or_api_key_is_an_error_that_quotes_neither() {
    let bw = FakeBw::new(None, false);
    let mut config = unlock_config();
    config.password = Some(Secret::new("planted-wrong-master-0451".to_owned()));
    let keeper = keeper(config, &bw);
    let failed = read(&keeper, "forge", &SecretFields::default()).unwrap_err();
    let shown = format!("{failed:?} {}", failed.message);
    nothing_planted_in(&shown);
    assert!(!shown.contains("planted-wrong-master-0451"));

    let bw = FakeBw::new(None, false);
    let mut config = unlock_config();
    config.client_secret = Some(Secret::new("planted-wrong-client-0451".to_owned()));
    let keeper = self::keeper(config, &bw);
    let failed = read(&keeper, "forge", &SecretFields::default()).unwrap_err();
    let shown = format!("{failed:?} {}", failed.message);
    assert!(!shown.contains("planted-wrong-client-0451"));
    nothing_planted_in(&shown);
}

#[test]
fn a_logged_out_cli_with_no_api_key_says_what_is_missing() {
    let bw = FakeBw::new(None, false);
    let mut config = unlock_config();
    config.client_id = None;
    config.client_secret = None;
    let keeper = keeper(config, &bw);
    let failed = read(&keeper, "forge", &SecretFields::default()).unwrap_err();
    assert!(failed.message.to_string().contains("client_id"));
}

#[test]
fn the_server_is_set_when_the_cli_is_logged_out_and_refused_when_it_is_logged_in_elsewhere() {
    let bw = FakeBw::new(Some("https://old.example"), false);
    let mut config = unlock_config();
    config.server = Some("https://vault.example/".to_owned());
    let keeper = keeper(config, &bw);
    read(&keeper, "forge", &SecretFields::default()).unwrap();
    assert_eq!(bw.count("config"), 1);
    assert_eq!(
        bw.vault.lock().unwrap().server.as_deref(),
        Some("https://vault.example")
    );

    let bw = FakeBw::new(Some("https://old.example"), true);
    let mut config = session_config();
    config.server = Some("https://vault.example".to_owned());
    let keeper = self::keeper(config, &bw);
    let failed = read(&keeper, "forge", &SecretFields::default()).unwrap_err();
    assert_eq!(failed.status, Status::GUATIAO_ERR_BAD_VALUE);
    assert_eq!(bw.count("get"), 0);

    // The server it already uses needs no change.
    let bw = FakeBw::new(Some("https://vault.example"), true);
    let mut config = session_config();
    config.server = Some("https://vault.example".to_owned());
    let keeper = self::keeper(config, &bw);
    read(&keeper, "forge", &SecretFields::default()).unwrap();
    assert_eq!(bw.count("config"), 0);
}

#[test]
fn settings_that_cannot_work_are_refused_and_the_weaker_ones_are_the_operators_to_set() {
    let bw = FakeBw::new(None, true);
    let build = |config: BitwardenConfig| Bitwarden::with_runner(config, bw.clone());

    assert!(build(BitwardenConfig::default()).is_err(), "no credential");
    let mut both = session_config();
    both.password = Some(Secret::new(MASTER.to_owned()));
    assert!(build(both).is_err());
    let mut half = unlock_config();
    half.client_secret = None;
    assert!(build(half).is_err());
    let mut with_session = session_config();
    with_session.client_id = Some("user.test".to_owned());
    with_session.client_secret = Some(Secret::new(CLIENT_SECRET.to_owned()));
    assert!(build(with_session).is_err());
    let mut zero = session_config();
    zero.timeout_secs = 0;
    assert!(build(zero).is_err());

    let mut http = session_config();
    http.server = Some("http://vault.example".to_owned());
    assert!(build(http.clone()).is_err(), "http is refused by default");
    http.allow_http = true;
    assert!(
        build(http).is_ok(),
        "and accepted when the operator says so"
    );
    let mut junk = session_config();
    junk.server = Some("not an address".to_owned());
    assert!(build(junk).is_err());
}

#[test]
fn the_provider_declares_a_field_and_refuses_the_reserved_ones() {
    let bw = FakeBw::new(None, true);
    let keeper = keeper(session_config(), &bw);
    assert_eq!(keeper.fields(), ["field"]);
    assert!(keeper.check_fields(&fields("password")).is_ok());
    let mut other = serde_json::Map::new();
    other.insert("vault".to_owned(), "x".into());
    assert!(keeper.check_fields(&SecretFields::new(other)).is_err());
    let refused = read(&keeper, "  ", &SecretFields::default()).unwrap_err();
    assert_eq!(refused.status, Status::GUATIAO_ERR_BAD_VALUE);
}

#[test]
fn no_provider_text_holds_a_credential_or_an_item_value() {
    let bw = FakeBw::new(None, false);
    let provider = Bitwarden::with_runner(unlock_config(), bw.clone()).unwrap();
    let config = unlock_config();
    nothing_planted_in(&format!("{provider:?} {config:?}"));
    let keeper = SecretKeeper::new(Box::new(provider)).unwrap();
    read(&keeper, "forge", &SecretFields::default()).unwrap();
    nothing_planted_in(&format!("{keeper:?}"));
    for key in ["absent", "twin"] {
        let failed = read(&keeper, key, &SecretFields::default()).unwrap_err();
        nothing_planted_in(&format!("{failed:?} {}", failed.message));
    }
    for call in bw.calls() {
        nothing_planted_in(&format!("{call:?}"));
    }
}

#[test]
fn a_store_is_not_offered() {
    let bw = FakeBw::new(None, true);
    let keeper = keeper(session_config(), &bw);
    let refused = keeper
        .store("forge", &SecretFields::default(), "value", None)
        .err()
        .unwrap();
    assert!(matches!(
        refused,
        ai6::directorates::q::secret_kind::SecretStoreError::NotOffered
    ));
}
