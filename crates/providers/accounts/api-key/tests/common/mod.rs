//! What the tests share: the stand-in program, a loopback server that answers a rate-limit read, and the grants.
#![allow(dead_code, reason = "each test file uses a part")]

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ai6_account_api_key::ApiKeyAccounts;
use coqui_acp_api::guatiao::library::Object;
use coqui_acp_api::{
    AccountGrant, AccountKeeper, AccountLoss, AccountRenewal, Credentials, ProcessSpawner,
};
use coqui_acp_harness::LocalSpawner;

/// The key every test hands over; no answer, error, log or argument may carry it.
pub const CANARY: &str = "sk-canary-5d0e91a27c";

/// The three kinds and the name of the credential each takes.
pub const KINDS: [(&str, &str); 3] = [
    ("anthropic-api-key", "api_key"),
    ("anthropic-auth-token", "auth_token"),
    ("codex-api-key", "api_key"),
];

pub fn profile() -> PathBuf {
    let tests = std::env::current_exe().expect("the test knows where it is");
    tests
        .parent()
        .and_then(Path::parent)
        .expect("a test binary is in target/<profile>/deps")
        .to_path_buf()
}

/// The stand-in for `claude` and `codex`: cargo builds it into `target/<profile>/examples` for these tests.
pub fn fake() -> String {
    profile()
        .join("examples")
        .join(format!("fake_harness{}", std::env::consts::EXE_SUFFIX))
        .to_string_lossy()
        .into_owned()
}

/// The built Guatiao library: cargo links it into the directory that holds the test binaries.
pub fn library() -> PathBuf {
    profile().join("deps").join(format!(
        "{}ai6_account_api_key{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    ))
}

pub fn grant(kind: &str, credential: &str, dir: &Path) -> AccountGrant {
    AccountGrant::new("acct", kind)
        .credentials(Credentials::from_iter([(credential, CANARY)]))
        .state_dir(dir.to_string_lossy())
}

pub fn spawner(dir: &Path) -> Object<dyn ProcessSpawner> {
    LocalSpawner::new().files(dir).into_object()
}

/// A keeper that remembers what it was told.
#[derive(Clone, Default)]
pub struct Heard {
    pub renewed: Arc<Mutex<Vec<AccountRenewal>>>,
    pub lost: Arc<Mutex<Vec<AccountLoss>>>,
}

impl AccountKeeper for Heard {
    fn renewed(
        &self,
        renewal: AccountRenewal,
    ) -> Result<(), coqui_acp_api::guatiao::library::ProviderError> {
        self.renewed.lock().unwrap().push(renewal);
        Ok(())
    }

    fn lost(
        &self,
        loss: AccountLoss,
    ) -> Result<(), coqui_acp_api::guatiao::library::ProviderError> {
        self.lost.lock().unwrap().push(loss);
        Ok(())
    }
}

/// A loopback server that answers every request with Anthropic's rate-limit headers (the reader takes them for any
/// vendor's key when they are there), and the requests it was sent, as text. The address is the OS's choice of port.
pub fn stand_in() -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let addr = listener.local_addr().expect("its address");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let heard = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut bytes = Vec::new();
            let mut chunk = [0_u8; 1024];
            while !bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => bytes.extend_from_slice(&chunk[..n]),
                }
            }
            heard
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(&bytes).into_owned());
            let body = r#"{"data":[]}"#;
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\n\
                 anthropic-ratelimit-requests-limit: 50\r\n\
                 anthropic-ratelimit-requests-remaining: 7\r\n\
                 anthropic-ratelimit-requests-reset: 2026-11-16T20:00:00Z\r\n\
                 Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (addr, seen)
}

/// The provider, set to run the stand-in program and read from `endpoint`.
pub fn provider(endpoint: &str) -> ApiKeyAccounts {
    let mut settings = ai6_account_api_key::ApiKeySettings::default();
    settings.claude.executable = fake();
    settings.claude.usage_endpoint = Some(endpoint.to_owned());
    settings.codex.executable = fake();
    settings.codex.usage_endpoint = Some(endpoint.to_owned());
    ApiKeyAccounts::new(settings)
}
