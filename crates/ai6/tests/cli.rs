use std::process::Command;

fn ai6() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ai6"));
    // A bootstrap file named in the test's own environment must not reach the command.
    command.env_remove("AI6_CONFIG");
    command
}

/// Writes `ai6.cfg` in `dir` keeping the state in `dir/state`, with `extra` appended, and
/// returns its path. Its directory is the configuration provider and holds the Registry.
fn bootstrap(dir: &std::path::Path, extra: &str) -> std::path::PathBuf {
    let path = dir.join("ai6.cfg");
    std::fs::write(&path, format!("[station]\nstate_dir = \"state\"\n{extra}")).unwrap();
    path
}

#[test]
fn serve_help_lists_only_what_starting_needs() {
    let output = ai6()
        .args(["serve", "--help"])
        .output()
        .expect("the AI6 command should start");

    assert!(output.status.success());
    let help = String::from_utf8(output.stdout).expect("help should be UTF-8");
    let flags: Vec<&str> = help
        .split_whitespace()
        .filter(|word| word.starts_with("--"))
        .map(|word| word.trim_end_matches([',', '.', ')']))
        .filter(|word| !word.contains('`'))
        .collect();
    let mut flags: Vec<&str> = flags.into_iter().filter(|flag| *flag != "--help").collect();
    flags.sort_unstable();
    flags.dedup();
    assert_eq!(
        flags,
        [
            "--config",
            "--listen",
            "--peer-listen",
            "--plugin-path",
            "--plugin-profile",
            "--provider",
            "--registry",
            "--state-dir",
            "--station",
        ]
    );
}

#[test]
fn plugins_pin_prints_an_entry_for_a_provider_library_and_refuses_anything_else() {
    let library = built_plugin("coqui_roles_plugin");
    let output = ai6()
        .args(["plugins", "pin"])
        .arg(&library)
        .output()
        .expect("the AI6 command should start");
    assert!(output.status.success(), "{output:?}");
    let entry = String::from_utf8(output.stdout).unwrap();
    assert!(entry.starts_with("[[library]]\n"), "{entry}");
    assert!(entry.contains("pin = \"sha256:"), "{entry}");

    let output = ai6()
        .args(["plugins", "pin"])
        .arg(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("the AI6 command should start");
    assert!(!output.status.success());
}

#[test]
fn plugins_pin_import_replaces_a_rebuilt_library_s_record_and_keeps_the_others() {
    use ai6::ConfigProvider as _;

    let root = tempfile::tempdir().unwrap();
    let config = bootstrap(root.path(), "[provider]\nlocation = \"sqlite:ai6.db\"\n");
    let plugins = root.path().join("plugins");
    std::fs::create_dir(&plugins).unwrap();
    let built = std::fs::read(built_plugin("coqui_roles_plugin")).unwrap();
    let name = |stem: &str| format!("{stem}.{}", std::env::consts::DLL_EXTENSION);
    let (first, second) = (plugins.join(name("first")), plugins.join(name("second")));
    std::fs::write(&first, &built).unwrap();
    std::fs::write(&second, &built).unwrap();
    let digest = |bytes: &[u8]| format!("sha256:{}", hex(&sha256(bytes)));
    let import = |paths: &[&std::path::Path]| {
        let mut command = ai6();
        command.args(["plugins", "pin", "--import", "--config"]);
        command.arg(&config).args(paths);
        command.output().expect("the AI6 command should start")
    };
    let stored = || {
        let sql =
            ai6::SqlProvider::open(&format!("sqlite:{}", root.path().join("ai6.db").display()))
                .unwrap();
        sql.definitions(ai6::ConfigRecord::Plugin, &ai6::ConfigScope::Global)
            .unwrap()
            .records
            .into_iter()
            .map(|(file, definition)| (file, definition.get_str("pin").unwrap().to_owned()))
            .collect::<Vec<_>>()
    };

    let output = import(&[&first, &second]);
    assert!(output.status.success(), "{output:?}");
    let said = text(&output.stdout);
    assert!(
        said.contains(&format!("added {}: pin {}", name("first"), digest(&built))),
        "{said}"
    );
    assert!(
        said.contains(&format!("added {}", name("second"))),
        "{said}"
    );
    assert_eq!(
        stored(),
        [
            (name("first"), digest(&built)),
            (name("second"), digest(&built))
        ]
    );

    // One library is rebuilt: its record follows its bytes, and the other stays as it was.
    let mut rebuilt = built.clone();
    rebuilt.extend_from_slice(b"rebuilt");
    std::fs::write(&first, &rebuilt).unwrap();
    let output = import(&[&first, &second]);
    assert!(output.status.success(), "{output:?}");
    let said = text(&output.stdout);
    assert!(
        said.contains(&format!(
            "changed {}: pin {} -> pin {}",
            name("first"),
            digest(&built),
            digest(&rebuilt)
        )),
        "{said}"
    );
    assert!(
        said.contains(&format!("unchanged {}", name("second"))),
        "{said}"
    );
    assert!(
        said.contains("1 of 2 plugin records written at global"),
        "{said}"
    );
    assert_eq!(
        stored(),
        [
            (name("first"), digest(&rebuilt)),
            (name("second"), digest(&built))
        ]
    );

    // Naming one library leaves every other record alone.
    std::fs::write(&first, &built).unwrap();
    let output = import(&[&first]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        stored(),
        [
            (name("first"), digest(&built)),
            (name("second"), digest(&built))
        ]
    );

    // A directory of family files takes no changes: nothing is written there.
    let files = tempfile::tempdir().unwrap();
    let read_only = bootstrap(files.path(), "");
    let output = ai6()
        .args(["plugins", "pin", "--import", "--config"])
        .arg(&read_only)
        .arg(&first)
        .output()
        .unwrap();
    assert!(!output.status.success(), "{output:?}");
    assert!(
        text(&output.stderr).contains("takes no changes"),
        "{output:?}"
    );
    assert!(!files.path().join("plugins.toml").exists());

    // --scope means nothing without --import.
    let output = ai6()
        .args(["plugins", "pin", "--scope", "station:a"])
        .arg(&first)
        .output()
        .unwrap();
    assert!(!output.status.success(), "{output:?}");
}

/// An access plugin Cargo built beside this test binary: they are dev-dependencies.
fn built_plugin(name: &str) -> std::path::PathBuf {
    let deps = std::env::current_exe().unwrap();
    std::fs::read_dir(deps.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.extension()
                .is_some_and(|extension| extension == std::env::consts::DLL_EXTENSION)
                && path
                    .file_name()
                    .is_some_and(|name_found| name_found.to_string_lossy().contains(name))
        })
        .expect("the plugin is built beside the test binary")
}

/// Runs `ai6 plugins` with these arguments.
macro_rules! plugins_run {
    ($($arg:expr),+ $(,)?) => {{
        let mut command = ai6();
        command.arg("plugins");
        $(command.arg($arg);)+
        command.output().expect("the AI6 command should start")
    }};
}

/// A deployment in a temporary directory: `ai6.cfg` and its records, `plugins/roles.EXT` with a
/// signature once signed, and a publisher key the test generated there.
struct Signed {
    root: tempfile::TempDir,
    key: std::path::PathBuf,
    publisher: String,
    library: std::path::PathBuf,
    config: std::path::PathBuf,
}

impl Signed {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let config = bootstrap(root.path(), "[station.plugins]\npaths = [\"plugins\"]\n");
        let plugins = root.path().join("plugins");
        std::fs::create_dir(&plugins).unwrap();
        let library = plugins.join(library_name());
        std::fs::copy(built_plugin("coqui_roles_plugin"), &library).unwrap();
        let key = root.path().join("publisher.key");
        let output = plugins_run!("keygen", "--out", &key);
        assert!(output.status.success(), "{output:?}");
        let publisher = String::from_utf8(output.stdout)
            .unwrap()
            .trim()
            .strip_prefix("publisher = \"")
            .unwrap()
            .strip_suffix('"')
            .unwrap()
            .to_owned();
        Self {
            root,
            key,
            publisher,
            library,
            config,
        }
    }

    fn sign(&self) {
        let output = plugins_run!("sign", "--key", &self.key, &self.library);
        assert!(output.status.success(), "{output:?}");
    }

    /// Writes `plugins.toml`, the provider's `plugin` records.
    fn records(&self, text: &str) {
        std::fs::write(self.root.path().join("plugins.toml"), text).unwrap();
    }

    fn publisher_entry(&self) -> String {
        format!(
            "[[library]]\nfile = \"{}\"\npublisher = \"{}\"\n",
            library_name(),
            self.publisher
        )
    }

    fn check(&self) -> std::process::Output {
        plugins_run!("check", "--config", &self.config)
    }
}

fn library_name() -> String {
    format!("roles.{}", std::env::consts::DLL_EXTENSION)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).into()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Standard base64 with padding: what a PEM file holds.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let group = u32::from(chunk[0]) << 16
            | u32::from(*chunk.get(1).unwrap_or(&0)) << 8
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for index in 0..4 {
            if index <= chunk.len() {
                let digit = (group >> (18 - 6 * index)) & 63;
                out.push(ALPHABET[digit as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A random Ed25519 key as OpenSSL writes one, PKCS#8 version 1 with no public key: its DER, its
/// PEM and its public half.
fn openssl_style_key() -> (Vec<u8>, String, String) {
    use ring::rand::SecureRandom;
    use ring::signature::KeyPair;
    let mut seed = [0u8; 32];
    ring::rand::SystemRandom::new().fill(&mut seed).unwrap();
    let mut der = vec![
        0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04,
        0x20,
    ];
    der.extend_from_slice(&seed);
    let pair = ring::signature::Ed25519KeyPair::from_seed_unchecked(&seed).unwrap();
    let pem = format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
        base64(&der)
    );
    let public = format!("ed25519:{}", hex(pair.public_key().as_ref()));
    (der, pem, public)
}

#[test]
fn plugins_keygen_sign_and_check_pass_over_the_tag_the_name_and_the_digest() {
    let signed = Signed::new();
    assert_eq!(signed.publisher.len(), "ed25519:".len() + 64);

    let output = plugins_run!("sign", "--key", &signed.key, &signed.library,);
    assert!(output.status.success(), "{output:?}");
    let name = library_name();
    let signature_path = signed.library.with_file_name(format!("{name}.sig"));
    assert_eq!(
        text(&output.stdout).trim(),
        signature_path.display().to_string()
    );

    // Spelled out here, and not through the crate's own function: the format is the contract.
    let signature = std::fs::read(&signature_path).unwrap();
    assert_eq!(signature.len(), 64);
    let mut message = b"ai6-provider-library-v1\0".to_vec();
    message.extend_from_slice(name.as_bytes());
    message.push(0);
    message.extend_from_slice(&sha256(&std::fs::read(&signed.library).unwrap()));
    let public = (0..32)
        .map(|index| {
            u8::from_str_radix(&signed.publisher["ed25519:".len()..][index * 2..][..2], 16).unwrap()
        })
        .collect::<Vec<u8>>();
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, public)
        .verify(&message, &signature)
        .expect("the signature is the key's, over the tag, the name and the digest");

    // The entry reads the same from the key text and from the key's file.
    for key in [
        std::ffi::OsString::from(&signed.publisher),
        signed.key.clone().into_os_string(),
    ] {
        let output = plugins_run!("pin", "--publisher", &key, &signed.library);
        assert!(output.status.success(), "{output:?}");
        let printed =
            ai6::PinSet::read(std::path::Path::new("plugins.toml"), &text(&output.stdout)).unwrap();
        // `-o` prints the same entries in any format a `plugins` file may be.
        for (format, name) in [("json", "plugins.json"), ("yaml", "plugins.yaml")] {
            let other = plugins_run!("pin", "--publisher", &key, "-o", format, &signed.library);
            assert!(other.status.success(), "{other:?}");
            let read = ai6::PinSet::read(std::path::Path::new(name), &text(&other.stdout));
            assert_eq!(read.unwrap(), printed, "{format}");
        }
        assert_eq!(printed.libraries[0].file, name);
        assert_eq!(
            printed.libraries[0].publisher.unwrap().to_string(),
            signed.publisher
        );
        assert_eq!(printed.libraries[0].pin, None);
        assert_eq!(printed.libraries[0].require, ai6::Require::Either);
        assert!(
            text(&output.stderr).contains(&format!(
                "publisher {} alone admits 1 library: anything it signed loads, older builds included",
                signed.publisher
            )),
            "{output:?}"
        );
    }
    signed.records(&signed.publisher_entry());

    let output = signed.check();
    assert!(output.status.success(), "{output:?}");
    let said = text(&output.stdout);
    assert!(
        said.contains(&format!(
            "sha256:{}",
            hex(&sha256(&std::fs::read(&signed.library).unwrap()))
        )) && said.contains(&format!("accepted: publisher {}", signed.publisher)),
        "{said}"
    );
    assert!(text(&output.stderr).contains("alone admits"), "{output:?}");
    assert!(
        !signed.root.path().join("state/plugins/verified").exists(),
        "a check writes no copy"
    );
}

#[test]
fn plugins_check_refuses_a_changed_byte_naming_the_digest() {
    let signed = Signed::new();
    signed.sign();
    signed.records(&signed.publisher_entry());
    assert!(signed.check().status.success());

    let original = std::fs::read(&signed.library).unwrap();
    let mut changed = original.clone();
    *changed.last_mut().unwrap() ^= 0x5a;
    std::fs::write(&signed.library, &changed).unwrap();
    let output = signed.check();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let said = text(&output.stdout);
    assert!(
        said.contains(&format!("sha256:{}", hex(&sha256(&changed)))),
        "{said}"
    );
    assert!(
        said.contains(&format!(
            "refused: publisher {}: the signature does not verify",
            signed.publisher
        )),
        "{said}"
    );

    // A digest entry says what it expected as well.
    signed.records(&format!(
        "[[library]]\nfile = \"{}\"\npin = \"sha256:{}\"\n",
        library_name(),
        hex(&sha256(&original))
    ));
    let output = signed.check();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        text(&output.stdout).contains(&format!(
            "expected sha256:{}, found sha256:{}",
            hex(&sha256(&original)),
            hex(&sha256(&changed))
        )),
        "{output:?}"
    );
}

#[test]
fn plugins_check_refuses_a_signature_made_for_another_file_name() {
    let signed = Signed::new();
    signed.sign();
    // The same bytes and signature, moved into another provider's slot.
    let other = format!("other.{}", std::env::consts::DLL_EXTENSION);
    let plugins = signed.library.parent().unwrap();
    std::fs::rename(&signed.library, plugins.join(&other)).unwrap();
    std::fs::rename(
        plugins.join(format!("{}.sig", library_name())),
        plugins.join(format!("{other}.sig")),
    )
    .unwrap();
    signed.records(&format!(
        "[[library]]\nfile = \"{other}\"\npublisher = \"{}\"\n",
        signed.publisher
    ));
    let output = signed.check();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        text(&output.stdout).contains(&format!(
            "refused: publisher {}: the signature does not verify",
            signed.publisher
        )),
        "{output:?}"
    );
}

#[test]
fn plugins_check_refuses_another_key_a_missing_signature_and_a_library_with_no_entry() {
    let signed = Signed::new();
    let (_, _, stranger) = openssl_style_key();
    signed.sign();
    signed.records(&format!(
        "[[library]]\nfile = \"{}\"\npublisher = \"{stranger}\"\n",
        library_name()
    ));
    let output = signed.check();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        text(&output.stdout).contains(&format!(
            "refused: publisher {stranger}: the signature does not verify"
        )),
        "{output:?}"
    );

    signed.records(&signed.publisher_entry());
    std::fs::remove_file(
        signed
            .library
            .with_file_name(format!("{}.sig", library_name())),
    )
    .unwrap();
    let output = signed.check();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        text(&output.stdout).contains(&format!("no signature file {}.sig", library_name())),
        "{output:?}"
    );

    signed.records("");
    let output = signed.check();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(text(&output.stdout).contains("unpinned"), "{output:?}");

    // With nothing to look at, a check has shown nothing.
    std::fs::remove_file(&signed.library).unwrap();
    let output = signed.check();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        text(&output.stderr).contains("no AI6 provider library to check"),
        "{output:?}"
    );
}

#[test]
fn plugins_check_under_require_both_wants_the_exact_bytes_and_lists_no_weakening() {
    let signed = Signed::new();
    signed.sign();
    let original = std::fs::read(&signed.library).unwrap();
    signed.records(&format!(
        "[[library]]\nfile = \"{}\"\npin = \"sha256:{}\"\npublisher = \"{}\"\nrequire = \"both\"\n",
        library_name(),
        hex(&sha256(&original)),
        signed.publisher
    ));
    let output = signed.check();
    assert!(output.status.success(), "{output:?}");
    assert!(
        text(&output.stdout).contains(&format!(
            "accepted: pin sha256:{} and publisher {}",
            hex(&sha256(&original)),
            signed.publisher
        )),
        "{output:?}"
    );
    assert!(!text(&output.stderr).contains("alone admits"), "{output:?}");

    // A rebuild its publisher signed is still not the pinned bytes.
    let mut rebuilt = original.clone();
    rebuilt.extend_from_slice(b"rebuilt");
    std::fs::write(&signed.library, &rebuilt).unwrap();
    signed.sign();
    let output = signed.check();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        text(&output.stdout).contains(&format!(
            "expected sha256:{}, found sha256:{}",
            hex(&sha256(&original)),
            hex(&sha256(&rebuilt))
        )),
        "{output:?}"
    );
}

#[test]
fn plugins_keygen_refuses_to_overwrite() {
    let signed = Signed::new();
    let held = std::fs::read(&signed.key).unwrap();
    let output = plugins_run!("keygen", "--out", &signed.key);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(std::fs::read(&signed.key).unwrap(), held);
    assert!(output.stdout.is_empty(), "{output:?}");
}

#[test]
fn plugins_sign_refuses_what_is_not_a_provider_library_and_a_file_that_is_no_key() {
    let signed = Signed::new();
    let notes = signed.root.path().join("notes.txt");
    std::fs::write(&notes, "text").unwrap();
    let output = plugins_run!("sign", "--key", &signed.key, &notes);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(!signed.root.path().join("notes.txt.sig").exists());

    let output = plugins_run!("sign", "--key", &notes, &signed.library);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        text(&output.stderr).contains("not a PKCS#8 Ed25519 private key"),
        "{output:?}"
    );
    assert!(
        !signed
            .library
            .with_file_name(format!("{}.sig", library_name()))
            .exists()
    );
}

#[test]
fn plugins_sign_and_pin_read_a_key_as_openssl_writes_one() {
    let signed = Signed::new();
    let (der, pem, public) = openssl_style_key();
    let der_path = signed.root.path().join("openssl.der");
    let pem_path = signed.root.path().join("openssl.pem");
    std::fs::write(&der_path, der).unwrap();
    std::fs::write(&pem_path, pem).unwrap();
    signed.records(&format!(
        "[[library]]\nfile = \"{}\"\npublisher = \"{public}\"\n",
        library_name()
    ));
    for key in [&der_path, &pem_path] {
        let output = plugins_run!("pin", "--publisher", key, &signed.library);
        assert!(text(&output.stdout).contains(&public), "{output:?}");
        let output = plugins_run!("sign", "--key", key, &signed.library);
        assert!(output.status.success(), "{output:?}");
        assert!(signed.check().status.success());
    }
}

#[test]
fn plugins_key_text_appears_in_no_output() {
    let signed = Signed::new();
    let der = std::fs::read(&signed.key).unwrap();
    // The layout `spilled` assumes: the seed derives the public key this key prints.
    let seed = &der[16..48];
    assert!(
        signed
            .publisher
            .ends_with(&hex(ring::signature::KeyPair::public_key(
                &ring::signature::Ed25519KeyPair::from_seed_unchecked(seed).unwrap()
            )
            .as_ref())),
        "those are the bytes the assertions below look for"
    );
    let pem_path = signed.root.path().join("broken.pem");
    std::fs::write(
        &pem_path,
        format!(
            "-----BEGIN PRIVATE KEY-----\n{}!\n-----END PRIVATE KEY-----\n",
            base64(&der)
        ),
    )
    .unwrap();
    signed.records(&signed.publisher_entry());

    let spilled = |der: &[u8], output: std::process::Output| {
        // PKCS#8 version 2 as `ring` writes it: 16 bytes of framing, then the secret seed.
        let seed = &der[16..48];
        for stream in [&output.stdout, &output.stderr] {
            let said = text(stream);
            assert!(!stream.windows(32).any(|part| part == seed), "{output:?}");
            assert!(!said.contains(&hex(seed)), "{output:?}");
            assert!(!said.contains(&hex(der)), "{output:?}");
            assert!(!said.contains(&base64(der)), "{output:?}");
            assert!(!said.contains(&format!("{der:?}")), "{output:?}");
            assert!(!said.contains("PRIVATE KEY-----"), "{output:?}");
        }
    };

    // A new key, with what `keygen` said held up against that key.
    let fresh = signed.root.path().join("fresh.key");
    let output = plugins_run!("keygen", "--out", &fresh);
    spilled(&std::fs::read(&fresh).unwrap(), output);

    let spilled = |output| spilled(&der, output);
    spilled(plugins_run!("keygen", "--out", &signed.key));
    spilled(plugins_run!("sign", "--key", &signed.key, &signed.library));
    spilled(plugins_run!(
        "pin",
        "--publisher",
        &signed.key,
        &signed.library,
    ));
    spilled(signed.check());
    // Each way the key file is handed to the wrong place, and a key that does not parse.
    spilled(plugins_run!("sign", "--key", &signed.key, &signed.key));
    spilled(plugins_run!("pin", &signed.key));
    spilled(plugins_run!("sign", "--key", &pem_path, &signed.library));
    spilled(plugins_run!(
        "pin",
        "--publisher",
        &pem_path,
        &signed.library,
    ));
}

/// The library Windows signs in with is the one a deployment pins: the check that decides whether
/// a file is a provider library accepts it.
#[cfg(windows)]
#[test]
fn plugins_pin_and_sign_accept_the_system_access_plugin() {
    let signed = Signed::new();
    let library = signed.root.path().join(format!(
        "coqui_access_system_plugin.{}",
        std::env::consts::DLL_EXTENSION
    ));
    std::fs::copy(built_plugin("coqui_access_system_plugin"), &library).unwrap();
    let output = plugins_run!("pin", &library);
    assert!(output.status.success(), "{output:?}");
    assert!(
        text(&output.stdout).contains("pin = \"sha256:"),
        "{output:?}"
    );
    let output = plugins_run!("sign", "--key", &signed.key, &library);
    assert!(output.status.success(), "{output:?}");
    let output = plugins_run!("pin", "--publisher", &signed.key, &library);
    assert!(output.status.success(), "{output:?}");
    assert!(
        text(&output.stdout).contains(&signed.publisher),
        "{output:?}"
    );
}

/// What a process in a test waits for: generous, since it only ever ends the wait early.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(300);

fn until<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
    let deadline = std::time::Instant::now() + PATIENCE;
    loop {
        if let Some(value) = ready() {
            return value;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// A process stopped when dropped, so that a failed test leaves nothing running.
struct Running(std::process::Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn verified_copy(state: &std::path::Path, bytes: &[u8]) -> std::path::PathBuf {
    state.join("plugins").join("verified").join(format!(
        "sha256-{}.{}",
        hex(&sha256(bytes)),
        std::env::consts::DLL_EXTENSION
    ))
}

/// Starts a Station on a port of its own, and returns it with what it says about its plugins.
fn station_plugins(signed: &Signed, log: &std::path::Path) -> (Running, serde_json::Value) {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let log_file = std::fs::File::create(log).unwrap();
    let station = Running(
        ai6()
            .args(["serve", "--listen"])
            .arg(format!("127.0.0.1:{port}"))
            .arg("--config")
            .arg(&signed.config)
            .stdin(std::process::Stdio::null())
            .stdout(log_file.try_clone().unwrap())
            .stderr(log_file)
            .spawn()
            .expect("the AI6 command should start"),
    );
    let state = signed.root.path().join("state");
    let summary = until("the Station to answer", || {
        let token = std::fs::read_to_string(state.join("api-token")).ok()?;
        ureq::get(format!("http://127.0.0.1:{port}/internal/plugins"))
            .header("Authorization", format!("Bearer {}", token.trim()))
            .call()
            .ok()?
            .body_mut()
            .read_json::<serde_json::Value>()
            .ok()
    });
    (station, summary)
}

/// Every file under `directory` that holds `needle`.
fn holding_text(directory: &std::path::Path, needle: &str) -> bool {
    let Ok(listing) = std::fs::read_dir(directory) else {
        return false;
    };
    listing.filter_map(Result::ok).any(|entry| {
        let path = entry.path();
        if path.is_dir() {
            holding_text(&path, needle)
        } else {
            std::fs::read(&path).is_ok_and(|bytes| text(&bytes).contains(needle))
        }
    })
}

#[test]
fn plugins_a_station_under_strict_loads_a_rebuilt_library_with_no_record_change() {
    let signed = Signed::new();
    signed.sign();
    signed.records(&signed.publisher_entry());
    let records = std::fs::read(signed.root.path().join("plugins.toml")).unwrap();
    let state = signed.root.path().join("state");
    let log = signed.root.path().join("station.log");
    let original = std::fs::read(&signed.library).unwrap();

    let (first, summary) = station_plugins(&signed, &log);
    let shown = summary.to_string();
    assert_eq!(summary["profile"], "strict", "{shown}");
    assert_eq!(
        summary["checked"][0]["verdict"],
        format!("accepted: publisher {}", signed.publisher),
        "{shown}"
    );
    let line = format!(
        "publisher {} alone admits 1 library: anything it signed loads, older builds included",
        signed.publisher
    );
    assert_eq!(summary["weakened"][0], line.as_str(), "{shown}");
    assert!(verified_copy(&state, &original).exists(), "{shown}");
    assert!(
        std::fs::read_to_string(&log).unwrap().contains(&line),
        "the log says it too"
    );
    until("the check-in to carry the weakening", || {
        holding_text(&state.join("registry"), "alone admits").then_some(())
    });
    drop(first);

    // The build changes; the signature follows it; no record does.
    let mut rebuilt = original.clone();
    rebuilt.extend_from_slice(b"rebuilt");
    std::fs::write(&signed.library, &rebuilt).unwrap();
    signed.sign();

    let (second, summary) = station_plugins(&signed, &log);
    let shown = summary.to_string();
    assert_eq!(
        summary["checked"][0]["digest"],
        format!("sha256:{}", hex(&sha256(&rebuilt))),
        "{shown}"
    );
    assert_eq!(
        summary["loaded"][0],
        signed.library.display().to_string(),
        "{shown}"
    );
    assert!(verified_copy(&state, &rebuilt).exists(), "{shown}");
    assert!(
        verified_copy(&state, &original).exists(),
        "kept by the default: {shown}"
    );
    drop(second);

    // Told to keep nothing else, the next start clears the old build and only that.
    std::fs::write(
        &signed.config,
        "[station]\nstate_dir = \"state\"\n[station.plugins]\npaths = [\"plugins\"]\nkeep_verified = 0\n",
    )
    .unwrap();
    let (third, summary) = station_plugins(&signed, &log);
    let shown = summary.to_string();
    assert_eq!(
        summary["verified_removed"][0],
        verified_copy(&state, &original).display().to_string(),
        "{shown}"
    );
    assert!(!verified_copy(&state, &original).exists(), "{shown}");
    assert!(verified_copy(&state, &rebuilt).exists(), "{shown}");
    drop(third);

    assert_eq!(
        std::fs::read(signed.root.path().join("plugins.toml")).unwrap(),
        records
    );
}

#[test]
fn plugins_a_running_process_keeps_its_copy_while_another_clears_the_directory() {
    let signed = Signed::new();
    signed.sign();
    let pins = signed.root.path().join("pins.toml");
    std::fs::write(&pins, signed.publisher_entry()).unwrap();
    let state = signed.root.path().join("runner");
    let plugins = signed.library.parent().unwrap();
    let runner = || {
        let mut command = ai6();
        command
            .args(["runner", "serve", "--listen", "127.0.0.1:0", "--state-dir"])
            .arg(&state)
            .arg("--plugin-path")
            .arg(plugins)
            .arg("--pins")
            .arg(&pins)
            .args(["--keep-verified", "0"])
            .stdin(std::process::Stdio::null());
        command
    };
    let original = std::fs::read(&signed.library).unwrap();
    let old_copy = verified_copy(&state, &original);

    // One process has the build mapped and is running.
    let holder = Running(
        runner()
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    until("the first runner to start", || {
        state.join("runner.json").exists().then_some(())
    });
    assert!(old_copy.exists());

    // A second finds a new build and keeps nothing else. It then stops, the state directory
    // being taken, which is no part of this.
    let mut rebuilt = original.clone();
    rebuilt.extend_from_slice(b"rebuilt");
    std::fs::write(&signed.library, &rebuilt).unwrap();
    signed.sign();
    let output = runner().output().unwrap();
    let said = text(&output.stderr);
    assert!(said.contains("another runner serves"), "{said}");
    assert!(
        said.contains(&format!(
            "old verified copy left: {}: another process holds it",
            old_copy.display()
        )),
        "{said}"
    );
    assert!(old_copy.exists(), "{said}");
    assert!(verified_copy(&state, &rebuilt).exists(), "{said}");
    drop(holder);

    // With the holder gone, the same scan clears it.
    let log = signed.root.path().join("runner.log");
    let log_file = std::fs::File::create(&log).unwrap();
    let cleared = Running(
        runner()
            .stdout(log_file.try_clone().unwrap())
            .stderr(log_file)
            .spawn()
            .unwrap(),
    );
    until("the old copy to go", || (!old_copy.exists()).then_some(()));
    assert!(verified_copy(&state, &rebuilt).exists());
    drop(cleared);
}

#[test]
fn a_named_pin_set_that_does_not_exist_stops_the_runner() {
    let directory = tempfile::tempdir().unwrap();
    let missing = directory.path().join("absent-plugins.toml");
    let output = ai6()
        .args(["runner", "serve", "--state-dir"])
        .arg(directory.path().join("state"))
        .arg("--pins")
        .arg(&missing)
        .output()
        .expect("the AI6 command should start");
    assert!(!output.status.success());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(
        error.contains("absent-plugins.toml") && error.contains("does not exist"),
        "{error}"
    );
}

#[test]
fn harness_pin_prints_the_manifest_and_its_pin() {
    let checkout = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(checkout.path().join(".claude")).unwrap();
    std::fs::write(checkout.path().join(".claude/settings.json"), "{}").unwrap();
    let output = ai6()
        .args(["harness", "pin"])
        .arg(checkout.path())
        .output()
        .expect("the AI6 command should start");
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains(".claude/settings.json"), "{text}");
    assert!(
        text.lines().last().unwrap().starts_with("pin = \"sha256:"),
        "{text}"
    );
}

/// Her skills come from overlays: there is no command that pins a skill directory for her.
#[test]
fn assistant_has_no_pin_skill_command() {
    let output = ai6()
        .args(["assistant", "pin-skill", "."])
        .output()
        .expect("the AI6 command should start");
    assert!(!output.status.success());
    let text = String::from_utf8_lossy(&output.stderr);
    assert!(text.contains("pin-skill"), "{text}");
}

#[test]
fn a_station_record_the_station_refuses_stops_it() {
    for (station, named) in [
        ("safe_house_caches = [\"../outside\"]\n", "../outside"),
        ("stall_timeout = -1\n", "stall_timeout"),
        ("roles = [\"spy\"]\n", "station.roles"),
    ] {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("station.toml"), station).unwrap();
        let output = ai6()
            .args(["serve", "--listen", "127.0.0.1:0", "--config"])
            .arg(bootstrap(directory.path(), ""))
            .output()
            .expect("the AI6 command should start");
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains(named), "{station}: {error}");
    }
}

#[test]
fn theater_provision_names_what_is_missing_before_contacting_anything() {
    let config = tempfile::tempdir().unwrap();
    std::fs::write(
        config.path().join("theaters.toml"),
        // ssh is built into the Station, so the provider that is missing is one nothing loads.
        "[theater.box]\naccess = { transport = { provider = \"nonesuch\", config = {} } }\n",
    )
    .unwrap();
    let run = |theater: &str| {
        let output = ai6()
            .args(["theater", "provision", theater, "--check", "--config"])
            .arg(bootstrap(config.path(), ""))
            .output()
            .expect("the AI6 command should start");
        (
            output.status.success(),
            String::from_utf8(output.stderr).unwrap(),
        )
    };
    let (ok, error) = run("absent");
    assert!(!ok && error.contains("declares no Theater \"absent\""));
    let (ok, error) = run("box");
    assert!(
        !ok && error.contains("no provider `nonesuch` is loaded"),
        "{error}"
    );
}

#[test]
fn sleepers_are_listed_authorized_and_revoked() {
    let config = tempfile::tempdir().unwrap();
    let file = bootstrap(config.path(), "");
    std::fs::write(
        config.path().join("operations.toml"),
        "[operation.G]\n[operation.G.sleepers.deps]\nschedule = \"0 3 * * *\"\ntitle = \"Update dependencies\"\n",
    )
    .unwrap();
    let run = |args: &[&str]| {
        let output = ai6()
            .args(["sleeper", "--config"])
            .arg(&file)
            .args(args)
            .output()
            .expect("the AI6 command should start");
        (
            output.status.success(),
            String::from_utf8(output.stdout).unwrap(),
        )
    };

    assert!(run(&["list"]).1.contains("waiting for authorization"));
    let (ok, text) = run(&["authorize", "G", "deps"]);
    assert!(ok && text.contains("Authorized sleeper deps"), "{text}");
    assert!(run(&["list"]).1.contains("authorized by"));
    assert!(!run(&["authorize", "G", "missing"]).0);
    assert!(run(&["revoke", "G", "deps"]).1.contains("Revoked"));
    assert!(run(&["list"]).1.contains("waiting for authorization"));
}

#[test]
fn authorizing_a_sleeper_pinned_to_an_agent_without_the_role_is_refused_naming_the_role() {
    let config = tempfile::tempdir().unwrap();
    let file = bootstrap(config.path(), "");
    std::fs::write(
        config.path().join("operations.toml"),
        "[operation.G]\n[operation.G.sleepers.nightly]\nschedule = \"0 3 * * *\"\ntitle = \"Night\"\n\
         agent = \"007\"\nrole = \"intake\"\n[operation.G.sleepers.free]\nschedule = \"0 3 * * *\"\n\
         title = \"Free\"\nrole = \"intake\"\n",
    )
    .unwrap();
    std::fs::write(
        config.path().join("agents.toml"),
        "[role.intake]\npurpose = \"Take in.\"\npolicy = \"Report.\"\n\
         [role.review]\npurpose = \"Review.\"\npolicy = \"Report.\"\n\
         [agent.007]\nhandler = \"mock-agent\"\nroles = [\"review\"]\n",
    )
    .unwrap();
    let run = |args: &[&str]| {
        let output = ai6()
            .args(["sleeper", "--config"])
            .arg(&file)
            .args(args)
            .output()
            .expect("the AI6 command should start");
        (
            output.status.success(),
            String::from_utf8(output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap(),
        )
    };

    let (ok, _, error) = run(&["authorize", "G", "nightly"]);
    assert!(!ok, "refused");
    assert!(
        error.contains("sleeper nightly pins Agent 007")
            && error.contains("does not hold role intake")
            && error.contains("it holds: review"),
        "{error}"
    );
    let (_, listing, _) = run(&["list"]);
    assert!(
        listing.lines().any(|line| line.contains("nightly")
            && line.contains("waiting for authorization")
            && line.contains("its pin is unqualified")),
        "{listing}"
    );
    // Nothing was stored, and a sleeper with a role and no Agent has no pin to check.
    assert!(!listing.contains("authorized by"), "{listing}");
    assert!(run(&["authorize", "G", "free"]).0);
}

#[test]
fn a_sleeper_is_run_now_only_when_authorized_and_a_standing_one_is_not_run_over_itself() {
    let config = tempfile::tempdir().unwrap();
    let file = bootstrap(config.path(), "");
    std::fs::write(
        config.path().join("operations.toml"),
        "[operation.G]\n[operation.G.sleepers.deps]\nschedule = \"0 3 * * *\"\ntitle = \"Update dependencies\"\n\
         [operation.G.sleepers.tidy]\nschedule = \"0 3 * * *\"\ntitle = \"Tidy\"\nstanding = true\n",
    )
    .unwrap();
    let run = |args: &[&str]| {
        let output = ai6()
            .args(["sleeper", "--config"])
            .arg(&file)
            .args(args)
            .output()
            .expect("the AI6 command should start");
        (
            output.status.success(),
            String::from_utf8(output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap(),
        )
    };

    let (ok, _, error) = run(&["fire", "G", "deps"]);
    assert!(!ok && error.contains("not authorized"), "{error}");
    assert!(run(&["authorize", "G", "deps"]).0);
    let (ok, text, error) = run(&["fire", "G", "deps"]);
    assert!(
        ok && text.contains("queued now as window manual-"),
        "{text}{error}"
    );

    assert!(run(&["authorize", "G", "tidy"]).0);
    assert!(run(&["fire", "G", "tidy"]).0);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let (ok, _, error) = run(&["fire", "G", "tidy"]);
    assert!(!ok && error.contains("in flight"), "{error}");
    let (ok, _, error) = run(&["fire", "G", "tidy", "--supersede"]);
    assert!(!ok && error.contains("no Station holds it"), "{error}");
}

#[test]
fn identity_and_peers_work_on_a_state_directory_with_the_source_address_shown() {
    use ai6::station::identity::{Identity, PeerId, TrustStore, TrustStoreExt};

    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let file = bootstrap(dir.path(), "");
    let run = |args: &[&str]| {
        let output = ai6()
            .args(args)
            .arg("--config")
            .arg(&file)
            .output()
            .expect("the AI6 command should start");
        (
            output.status.success(),
            String::from_utf8(output.stdout).unwrap(),
        )
    };

    let (ok, shown) = run(&["identity"]);
    assert!(ok);
    assert!(shown.starts_with("sha256:"), "{shown}");
    let own = shown.trim().parse::<PeerId>().unwrap();
    assert_eq!(run(&["identity"]).1, shown, "the identity is kept");
    assert_eq!(
        Identity::read(&state.join("identity.pem"))
            .unwrap()
            .unwrap()
            .fingerprint(),
        own
    );

    let (ok, none) = run(&["peer", "waiting"]);
    assert!(ok && none.contains("No Stations are waiting"));

    let stranger = Identity::generate().unwrap();
    let source: std::net::SocketAddr = "192.0.2.7:4000".parse().unwrap();
    TrustStore::open(&state)
        .unwrap()
        .record_waiting_certificate(stranger.certificate_der(), Some(source));
    let (ok, waiting) = run(&["peer", "waiting"]);
    assert!(ok);
    assert!(
        waiting.contains(&stranger.fingerprint().to_string()),
        "{waiting}"
    );
    assert!(waiting.contains("192.0.2.7:4000"), "{waiting}");

    // Any spelling of the fingerprint is accepted, grouped base32 included.
    let (ok, accepted) = run(&[
        "peer",
        "accept",
        &stranger.fingerprint().to_base32_grouped(),
    ]);
    assert!(ok && accepted.contains("Accepted station"), "{accepted}");
    assert!(
        run(&["peer", "waiting"])
            .1
            .contains("No Stations are waiting")
    );
    assert!(!run(&["peer", "accept", &stranger.fingerprint().to_string()]).0);
}

#[test]
fn agents_are_quarantined_listed_and_released() {
    let dir = tempfile::tempdir().unwrap();
    let file = bootstrap(
        dir.path(),
        "[registry]
location = \"registry\"
",
    );
    let run = |args: &[&str]| {
        let output = ai6()
            .arg("quarantine")
            .args(args)
            .arg("--config")
            .arg(&file)
            .output()
            .expect("the AI6 command should start");
        (
            output.status.success(),
            String::from_utf8(output.stdout).unwrap(),
        )
    };

    assert!(run(&["list"]).1.contains("No Agents are quarantined"));
    let (ok, text) = run(&["add", "007", "looping", "--operation", "G"]);
    assert!(ok && text.contains("Quarantined 007 in G"), "{text}");
    let listed = run(&["list"]).1;
    assert!(
        listed.contains("007\tG\t") && listed.contains("looping"),
        "{listed}"
    );
    assert!(
        !run(&["release", "007"]).0,
        "a release names an Operation or --all"
    );
    assert!(
        run(&["release", "007", "--all", "--reason", "checked"])
            .1
            .contains("not quarantined")
    );
    assert!(
        !run(&["release", "007", "--operation", "G"]).0,
        "a release states why"
    );
    assert!(
        run(&["release", "007", "--operation", "G", "--reason", "checked"])
            .1
            .contains("Released 007")
    );
    assert!(run(&["list"]).1.contains("No Agents are quarantined"));
}

#[test]
fn a_detached_runner_relays_acp_until_it_stops() {
    use std::io::{BufRead, Write};
    use std::process::Stdio;

    let state = tempfile::tempdir().unwrap();
    // The settings come on standard input, as a Station starting a runner over a transport
    // sends them.
    let mut starter = ai6()
        .args([
            "runner",
            "serve",
            "--detach",
            "--settings",
            "-",
            "--state-dir",
        ])
        .arg(state.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the AI6 command should start");
    starter
        .stdin
        .take()
        .unwrap()
        .write_all(br#"{"runner": {"replay_batch": 5, "pump_poll": 0.5}}"#)
        .unwrap();
    // Only the first line is read: on Windows the runner inherits the starter's output pipe,
    // so the pipe stays open for as long as the runner runs.
    let mut line = String::new();
    std::io::BufRead::read_line(
        &mut std::io::BufReader::new(starter.stdout.take().unwrap()),
        &mut line,
    )
    .unwrap();
    assert!(starter.wait().unwrap().success());
    let info: serde_json::Value = serde_json::from_str(&line).unwrap();
    let pid = info["pid"].as_u64().unwrap();
    assert!(
        info["address"].as_str().unwrap().starts_with("127.0.0.1:"),
        "{info}"
    );

    // `ai6 runner connect` authenticates for its caller, says it is ready, then relays ACP.
    let connect = || {
        ai6()
            .args(["runner", "connect", "--state-dir"])
            .arg(state.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let mut child = connect();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = std::io::BufReader::new(child.stdout.take().unwrap());
    let mut ready = String::new();
    stdout.read_line(&mut ready).unwrap();
    assert_eq!(ready.trim(), "ai6-runner-connect-ready");
    let recorded = ai6::station::runner::RunnerHandoff::in_state_dir(state.path()).unwrap();
    assert_eq!(recorded.runner.replay_batch, 5);
    assert_eq!(
        recorded.runner.pump_poll,
        ai6::Seconds(std::time::Duration::from_millis(500))
    );
    let mut ask = |id: u32, method: &str, params: serde_json::Value| {
        let request =
            serde_json::json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        writeln!(stdin, "{request}").unwrap();
        stdin.flush().unwrap();
        let mut answer = String::new();
        stdout.read_line(&mut answer).unwrap();
        serde_json::from_str::<serde_json::Value>(&answer).unwrap()
    };
    let init = ask(1, "initialize", serde_json::json!({"protocolVersion": 1}));
    assert_eq!(init["result"]["agentInfo"]["name"], "ai6-runner", "{init}");
    assert_eq!(init["result"]["authMethods"][0]["id"], "ai6-runner-token");
    // The runner's refusal is relayed, not hidden: it has no such Run.
    let missing = ask(2, "_ai6/run_status", serde_json::json!({"key": "nothing"}));
    assert_eq!(missing["error"]["code"], -32002, "{missing}");
    drop(stdin);
    drop(stdout);
    let _ = child.wait();

    let stopped = if cfg!(windows) {
        Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/F"])
            .output()
    } else {
        Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .output()
    }
    .unwrap();
    assert!(stopped.status.success());
    let mut code = Some(0);
    for _ in 0..200 {
        let mut again = connect();
        drop(again.stdin.take());
        code = again.wait().unwrap().code();
        if code != Some(0) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    assert_eq!(code, Some(3), "a connect with no runner to answer exits 3");
}

#[test]
fn runner_settings_that_cannot_work_stop_the_runner() {
    let state = tempfile::tempdir().unwrap();
    let settings = state.path().join("given.json");
    std::fs::write(&settings, r#"{"runner": {"replay_batch": 0}}"#).unwrap();
    let output = ai6()
        .args(["runner", "serve", "--settings"])
        .arg(&settings)
        .arg("--state-dir")
        .arg(state.path())
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("runner.replay_batch"), "{stderr}");
}

/// Runs `ai6 green-ink gate` as Claude Code runs a `PreToolUse` hook: the hook's JSON on
/// standard input, no Cable endpoint in the environment.
fn gate(command: &str) -> std::process::Output {
    use std::io::Write;
    let mut child = ai6()
        .args(["green-ink", "gate"])
        .env_remove("AI6_CABLE_MCP_URL")
        .env_remove("AI6_CABLE_MCP_TOKEN")
        .current_dir(std::env::temp_dir())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("the AI6 command should start");
    let input = serde_json::json!({
        "run_id": "abc123",
        "cwd": std::env::temp_dir(),
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "tool_input": { "command": command, "description": "run it" },
    });
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn the_green_ink_hook_denies_a_governed_step_and_stays_silent_otherwise() {
    let held = gate("gh release create v1.2.0");
    assert!(held.status.success(), "a hook decision exits 0");
    let decision: serde_json::Value = serde_json::from_slice(&held.stdout).unwrap();
    let output = &decision["hookSpecificOutput"];
    assert_eq!(output["hookEventName"], "PreToolUse");
    assert_eq!(output["permissionDecision"], "deny");
    let reason = output["permissionDecisionReason"].as_str().unwrap();
    assert!(
        reason.contains("release tag v1.2.0") && reason.contains("no Station"),
        "{reason}"
    );

    let quiet = gate("cargo test --workspace");
    assert!(quiet.status.success());
    assert!(
        quiet.stdout.is_empty(),
        "nothing printed lets the call go on"
    );

    // Input the hook cannot read is denied, not let through.
    let mut child = ai6()
        .args(["green-ink", "gate", "--cable-url", "http://127.0.0.1:9/mcp"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("the AI6 command should start");
    {
        use std::io::Write;
        child.stdin.take().unwrap().write_all(b"not json").unwrap();
    }
    let garbled = child.wait_with_output().unwrap();
    assert!(garbled.status.success());
    let decision: serde_json::Value = serde_json::from_slice(&garbled.stdout).unwrap();
    assert_eq!(decision["hookSpecificOutput"]["permissionDecision"], "deny");
}

#[test]
fn config_keeps_only_what_concerns_the_bootstrap_file() {
    for removed in ["import", "show", "rm", "export"] {
        let output = ai6().args(["config", removed]).output().unwrap();
        assert!(!output.status.success(), "{removed}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("unrecognized subcommand"),
            "{removed}: {error}"
        );
    }
    let help = ai6().args(["config", "--help"]).output().unwrap();
    let help = String::from_utf8_lossy(&help.stdout);
    for kept in ["schema", "path", "public"] {
        assert!(help.contains(kept), "{kept}: {help}");
    }
}

/// Every file under `root`, read whole, so a planted value can be looked for in all of them.
fn files_under(root: &std::path::Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if let Ok(bytes) = std::fs::read(&path) {
                found.push((path, bytes));
            }
        }
    }
    found
}

#[test]
fn a_login_is_added_from_a_host_shared_with_a_station_and_forgotten_and_never_printed() {
    const PLANTED: &str = "planted-refresh-0451";
    let dir = tempfile::tempdir().unwrap();
    let (succeed, fail): (&[&str], &[&str]) = if cfg!(windows) {
        (&["cmd", "/c", "exit 0"], &["cmd", "/c", "exit 1"])
    } else {
        (&["true"], &["false"])
    };
    let quoted = |argv: &[&str]| {
        format!(
            "[{}]",
            argv.iter()
                .map(|part| format!("\"{part}\""))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    std::fs::write(
        dir.path().join("loadouts.toml"),
        format!(
            "[pool.free]\nhandler = \"acp\"\n\
             [pool.free.account.plain]\nkind = \"harness-login\"\nfiles = [\".fake/auth.json\"]\n\
             [pool.free.account.good]\nkind = \"harness-login\"\nfiles = [\".fake/auth.json\"]\nlogout_command = {}\n\
             [pool.free.account.bad]\nkind = \"harness-login\"\nfiles = [\".fake/auth.json\"]\nlogout_command = {}\n",
            quoted(succeed),
            quoted(fail)
        ),
    )
    .unwrap();
    let host_a = bootstrap(
        dir.path(),
        "id = \"host-a\"\n[registry]\nlocation = \"registry\"\n",
    );
    let host_b = dir.path().join("ai6.b.cfg");
    std::fs::write(
        &host_b,
        "[station]\nstate_dir = \"state-b\"\nid = \"host-b\"\n[registry]\nlocation = \"registry\"\n",
    )
    .unwrap();
    let host_c = dir.path().join("ai6.c.cfg");
    std::fs::write(
        &host_c,
        "[station]\nstate_dir = \"state-c\"\nid = \"host-c\"\n[registry]\nlocation = \"registry\"\n",
    )
    .unwrap();
    let secret_trust = |args: &[&str]| {
        let output = ai6()
            .arg("secret-trust")
            .args(args)
            .output()
            .expect("the AI6 command should start");
        assert!(
            output.status.success(),
            "secret-trust {:?} failed: {}{}",
            args,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let root_key = dir.path().join("root.key");
    let root_pub = secret_trust(&["keygen", "--out", root_key.to_str().unwrap()])
        .trim()
        .to_owned();
    let pin = |state: &str, extra: &[&str]| {
        std::fs::create_dir_all(dir.path().join(state)).unwrap();
        let trust_path = dir.path().join(state).join("sealing.trust");
        let mut args = vec![
            "pin",
            "--out",
            trust_path.to_str().unwrap(),
            "--root",
            &root_pub,
        ];
        args.extend_from_slice(extra);
        secret_trust(&args);
    };
    let certify = |config: &std::path::Path, station: &str| {
        let keys = secret_trust(&["station-keys", "--config", config.to_str().unwrap()]);
        let sealing = keys
            .lines()
            .find_map(|line| line.strip_prefix("sealing-key\t"))
            .expect("sealing-key")
            .to_owned();
        let signing = keys
            .lines()
            .find_map(|line| line.strip_prefix("signing-key\t"))
            .expect("signing-key")
            .to_owned();
        secret_trust(&[
            "certify-station",
            "--issuer",
            root_key.to_str().unwrap(),
            "--station",
            station,
            "--sealing-key",
            &sealing,
            "--signing-key",
            &signing,
            "--serial",
            "1",
            "--days",
            "30",
            "--publish",
            "--config",
            config.to_str().unwrap(),
        ]);
    };
    pin("state", &[]);
    pin("state-b", &[]);
    pin("state-c", &[]);
    let signed_in = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(signed_in.path().join(".fake")).unwrap();
    std::fs::write(
        signed_in.path().join(".fake/auth.json"),
        format!("{{\"refresh_token\":\"{PLANTED}\",\"expires_at\":4102444800}}"),
    )
    .unwrap();
    let run = |config: &std::path::Path, args: &[&str]| {
        let output = ai6()
            .arg("pools")
            .args(args)
            .arg("--config")
            .arg(config)
            .output()
            .expect("the AI6 command should start");
        let (out, err) = (
            String::from_utf8(output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap(),
        );
        assert!(
            !out.contains(PLANTED) && !err.contains(PLANTED),
            "a login's contents are never printed: {out}{err}"
        );
        (output.status.success(), format!("{out}{err}"))
    };
    let from = signed_in.path().to_str().unwrap();
    let add = |account: &str, extra: &[&str]| {
        let mut args = vec![
            "add-login",
            "free",
            account,
            "--handler",
            "acp",
            "--from",
            from,
        ];
        args.extend_from_slice(extra);
        run(&host_a, &args)
    };

    // An uncertified Station is refused even on its own add-login; certifying it allows it.
    let (ok, text) = add("plain", &[]);
    assert!(!ok && text.contains("not certified"), "{text}");
    certify(&host_a, "host-a");

    // The wrong handler is refused; a file that is not there is refused.
    let (ok, text) = run(
        &host_a,
        &[
            "add-login",
            "free",
            "plain",
            "--handler",
            "claude",
            "--from",
            from,
        ],
    );
    assert!(!ok && text.contains("serves the handler"), "{text}");
    let empty = tempfile::tempdir().unwrap();
    let (ok, text) = run(
        &host_a,
        &[
            "add-login",
            "free",
            "plain",
            "--handler",
            "acp",
            "--from",
            empty.path().to_str().unwrap(),
        ],
    );
    assert!(!ok && text.contains("no file"), "{text}");

    for account in ["plain", "good", "bad"] {
        let (ok, text) = add(account, &[]);
        assert!(
            ok && text.contains(&format!("Sealed free/{account}'s login to host-a")),
            "{text}"
        );
    }
    assert!(signed_in.path().join(".fake/auth.json").exists());
    // Sealed: the planted refresh token is in no file of the Registry or the Station's state.
    for (path, bytes) in files_under(dir.path()) {
        assert!(
            !String::from_utf8_lossy(&bytes).contains(PLANTED),
            "{}",
            path.display()
        );
    }
    let (ok, text) = add("plain", &[]);
    assert!(!ok && text.contains("--replace"), "{text}");
    let (ok, text) = add("plain", &["--replace"]);
    assert!(ok, "{text}");
    let (_, listed) = run(&host_a, &["list"]);
    assert!(listed.contains("free/plain\tsealed to host-a"), "{listed}");

    // Another Station is refused until it holds a Station certificate, even after publishing its key.
    let (ok, text) = run(&host_a, &["add-station", "free", "good", "host-b"]);
    assert!(
        !ok && text.contains("host-b") && text.contains("not certified"),
        "uncertified host-b refused: {text}"
    );
    let (ok, _) = run(&host_b, &["remove-station", "free", "good", "host-a"]);
    assert!(!ok, "host-b holds nothing, but its key is now published");
    let (ok, text) = run(&host_a, &["add-station", "free", "good", "host-b"]);
    assert!(
        !ok && text.contains("certify-station"),
        "published key alone is refused: {text}"
    );
    certify(&host_b, "host-b");
    let (ok, text) = run(&host_a, &["add-station", "free", "good", "host-b"]);
    assert!(ok, "{text}");
    let (_, listed) = run(&host_a, &["list"]);
    assert!(
        listed.contains("free/good\tsealed to host-a, host-b"),
        "{listed}"
    );
    // Certified host-b can open and act on the sealed login; host-c needs --uncertified-stations.
    let (ok, text) = run(&host_b, &["remove-station", "free", "good", "host-b"]);
    assert!(ok, "host-b should open the login sealed to it: {text}");
    let (ok, text) = run(&host_a, &["add-station", "free", "good", "host-b"]);
    assert!(ok, "{text}");
    let (ok, _) = run(&host_c, &["remove-station", "free", "good", "host-a"]);
    assert!(!ok, "host-c publishes its key");
    let (ok, text) = run(&host_a, &["add-station", "free", "good", "host-c"]);
    assert!(!ok && text.contains("not certified"), "{text}");
    pin("state", &["--uncertified-stations"]);
    let (ok, text) = run(&host_a, &["add-station", "free", "good", "host-c"]);
    assert!(ok, "weakening accepts uncertified host-c: {text}");
    let (ok, text) = run(&host_c, &["remove-station", "free", "good", "host-c"]);
    assert!(
        ok,
        "host-c reads back what was sealed under the weakening: {text}"
    );
    pin("state", &[]);
    let (ok, text) = run(&host_a, &["remove-station", "free", "good", "host-b"]);
    assert!(ok, "{text}");
    let (ok, text) = run(&host_a, &["remove-station", "free", "good", "host-a"]);
    assert!(!ok, "the last Station stays: {text}");

    // Removing: signing out needs a command and keeps the login when it fails.
    let (ok, text) = run(&host_a, &["remove-login", "free", "plain", "--sign-out"]);
    assert!(!ok && text.contains("logout_command"), "{text}");
    let (ok, text) = run(&host_a, &["remove-login", "free", "bad", "--sign-out"]);
    assert!(!ok && text.contains("the login was kept"), "{text}");
    let (ok, text) = run(&host_a, &["remove-login", "free", "good", "--sign-out"]);
    assert!(ok && text.contains("out at its provider"), "{text}");
    let (ok, text) = run(&host_a, &["remove-login", "free", "bad"]);
    assert!(ok && text.contains("still signed in"), "{text}");
    let (_, listed) = run(&host_a, &["list"]);
    assert!(listed.contains("free/plain\tsealed to host-a"), "{listed}");
    assert!(
        !listed.contains("free/good\t") && !listed.contains("free/bad\t"),
        "{listed}"
    );
}

#[test]
fn api_token_rotate_replaces_the_token_and_the_running_station_refuses_the_old_one() {
    let root = tempfile::tempdir().unwrap();
    let config = bootstrap(root.path(), "");
    let state = root.path().join("state");
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let log = std::fs::File::create(root.path().join("station.log")).unwrap();
    let _station = Running(
        ai6()
            .args(["serve", "--listen"])
            .arg(format!("127.0.0.1:{port}"))
            .arg("--config")
            .arg(&config)
            .stdin(std::process::Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .expect("the AI6 command should start"),
    );
    let url = format!("http://127.0.0.1:{port}/internal/plugins");
    let status = |token: &str| {
        ureq::get(url.clone())
            .config()
            .http_status_as_error(false)
            .build()
            .header("Authorization", format!("Bearer {token}"))
            .call()
            .map(|response| response.status().as_u16())
            .ok()
    };
    let old = until("the Station to answer with its token", || {
        let token = std::fs::read_to_string(state.join("api-token")).ok()?;
        (status(token.trim())? == 200).then(|| token.trim().to_owned())
    });

    let rotated = ai6()
        .args(["api-token", "rotate", "--config"])
        .arg(&config)
        .output()
        .unwrap();
    assert!(rotated.status.success(), "{rotated:?}");
    let said = text(&rotated.stdout);
    assert!(said.contains("api-token"), "it names the file: {said}");
    let new = std::fs::read_to_string(state.join("api-token")).unwrap();
    let new = new.trim();
    assert_ne!(new, old);
    assert!(
        !said.contains(new) && !text(&rotated.stderr).contains(new),
        "the token is never printed"
    );

    assert_eq!(status(&old), Some(401), "the old token is refused at once");
    assert_eq!(
        status(new),
        Some(200),
        "the new one is honored with no restart"
    );
    assert_eq!(status("nothing"), Some(401));
}

#[test]
fn secret_trust_revoke_signs_for_the_root_and_publishes_to_the_registry() {
    use ai6::directorates::q::sealing::{PublicKey, Revocation, Trust};
    let dir = tempfile::tempdir().unwrap();
    let config = bootstrap(
        dir.path(),
        "id = \"host-a\"\n[registry]\nlocation = \"registry\"\n",
    );
    let secret_trust = |args: &[&str]| {
        let output = ai6()
            .arg("secret-trust")
            .args(args)
            .output()
            .expect("the AI6 command should start");
        assert!(
            output.status.success(),
            "secret-trust {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let root_key = dir.path().join("root.key");
    let root = secret_trust(&["keygen", "--out", root_key.to_str().unwrap()])
        .trim()
        .to_owned();
    let printed = secret_trust(&[
        "revoke",
        "--root",
        root_key.to_str().unwrap(),
        "--subject",
        "station:b",
        "--serial",
        "1",
        "--publish",
        "--config",
        config.to_str().unwrap(),
    ]);
    assert!(printed.contains("Stored the revocation"), "{printed}");
    // What it stored is read from the Registry by a Trust that pins the root, and by no other.
    let registry =
        ai6::directorates::registry::store::FileRegistry::open(dir.path().join("registry"));
    let pinned = Trust::builder(vec![PublicKey::parse(&root).unwrap()])
        .revocation_refresh(0.0)
        .build();
    assert_eq!(pinned.refresh_revocations(&registry, 1.0).unwrap(), 1);
    assert!(pinned.is_revoked("station:b", 1));
    assert!(!pinned.is_revoked("station:b", 2));
    let other = Trust::builder(vec![
        ai6::directorates::q::sealing::SigningKey::generate().public_key(),
    ])
    .revocation_refresh(0.0)
    .build();
    assert_eq!(other.refresh_revocations(&registry, 1.0).unwrap(), 0);
    assert!(!other.is_revoked("station:b", 1));
    use ai6::directorates::registry::backend::AuditStore;
    let records = registry.list_audit(10).unwrap();
    let actions: Vec<&str> = records.iter().map(|entry| entry.action.as_str()).collect();
    assert_eq!(records.len(), 2, "{actions:?}");
    assert!(
        actions.contains(&"station.certificate.revoke.intent"),
        "{actions:?}"
    );
    assert!(
        actions.contains(&"station.certificate.revoked"),
        "{actions:?}"
    );
    assert!(
        records
            .iter()
            .all(|entry| entry.resource.as_deref() == Some("station:b"))
    );
    assert!(records.iter().all(|entry| entry.target == "serial 1"));
    // Without --publish it prints the signed revocation.
    let text = secret_trust(&[
        "revoke",
        "--root",
        root_key.to_str().unwrap(),
        "--subject",
        "m",
        "--serial",
        "3",
    ]);
    let revocation = Revocation::from_json(text.trim()).unwrap();
    assert!(pinned.revoke(&revocation).unwrap());
    assert!(pinned.is_revoked("m", 3));
}

#[test]
fn secret_trust_run_as_root_leaves_sealing_files_owned_by_the_directory_owner() {
    #[cfg(not(unix))]
    {
        eprintln!("skipped: Unix directory ownership test is Unix-only");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;

        let probe_dir = tempfile::tempdir().unwrap();
        let probe_file = probe_dir.path().join("probe");
        std::fs::write(&probe_file, b"").unwrap();
        if std::fs::metadata(&probe_file).unwrap().uid() != 0 {
            eprintln!(
                "skipped: requires root (euid == 0) to chown a test directory to another user"
            );
            return;
        }
        let (uid, gid) = std::fs::read_to_string("/etc/passwd")
            .ok()
            .and_then(|passwd| {
                passwd.lines().find_map(|line| {
                    let mut fields = line.split(':');
                    let name = fields.next()?;
                    let _ = fields.next()?;
                    let uid = fields.next()?.parse::<u32>().ok()?;
                    let gid = fields.next()?.parse::<u32>().ok()?;
                    (name == "nobody" && uid != 0).then_some((uid, gid))
                })
            })
            .unwrap_or((65534, 65534));

        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        std::fs::create_dir_all(&state).unwrap();
        std::os::unix::fs::chown(&state, Some(uid), Some(gid)).unwrap();
        let config = bootstrap(
            dir.path(),
            "id = \"host-a\"\n[registry]\nlocation = \"registry\"\n",
        );

        let secret_trust = |args: &[&str]| {
            let output = ai6()
                .arg("secret-trust")
                .args(args)
                .output()
                .expect("the AI6 command should start");
            assert!(
                output.status.success(),
                "secret-trust {args:?} failed: {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).unwrap()
        };

        let root_key = dir.path().join("root.key");
        let root_pub = secret_trust(&["keygen", "--out", root_key.to_str().unwrap()])
            .trim()
            .to_owned();
        let trust_path = state.join("sealing.trust");
        secret_trust(&[
            "pin",
            "--out",
            trust_path.to_str().unwrap(),
            "--root",
            &root_pub,
        ]);

        let keys = secret_trust(&["station-keys", "--config", config.to_str().unwrap()]);
        let sealing_key = keys
            .lines()
            .find_map(|line| line.strip_prefix("sealing-key\t"))
            .expect("sealing-key")
            .to_owned();
        let signing_key = keys
            .lines()
            .find_map(|line| line.strip_prefix("signing-key\t"))
            .expect("signing-key")
            .to_owned();
        let cert_path = state.join("sealing.cert");
        secret_trust(&[
            "certify-station",
            "--issuer",
            root_key.to_str().unwrap(),
            "--station",
            "host-a",
            "--sealing-key",
            &sealing_key,
            "--signing-key",
            &signing_key,
            "--headquarters",
            "--serial",
            "1",
            "--days",
            "30",
            "--out",
            cert_path.to_str().unwrap(),
            "--publish",
            "--config",
            config.to_str().unwrap(),
        ]);

        let m_key = dir.path().join("m.key");
        let m_pub = secret_trust(&["keygen", "--out", m_key.to_str().unwrap()])
            .trim()
            .to_owned();
        let m_cert_json = secret_trust(&[
            "certify",
            "--root",
            root_key.to_str().unwrap(),
            "--subject",
            "m",
            "--key",
            &m_pub,
            "--purpose",
            "scope-key-records",
            "--purpose",
            "secret-requests",
            "--purpose",
            "station-sealing",
            "--serial",
            "1",
            "--days",
            "30",
        ]);
        let m_cert = dir.path().join("m.cert");
        std::fs::write(&m_cert, m_cert_json).unwrap();
        secret_trust(&[
            "seal-key",
            "--key",
            m_key.to_str().unwrap(),
            "--certificate",
            m_cert.to_str().unwrap(),
            "--station",
            "host-a",
            "--config",
            config.to_str().unwrap(),
        ]);

        for name in [
            "sealing.trust",
            "sealing.key",
            "sealing.sign",
            "sealing.cert",
            "sealing.marks",
            "sealing.marks.lock",
        ] {
            let path = state.join(name);
            let meta = std::fs::metadata(&path).unwrap();
            assert_eq!(
                (meta.uid(), meta.gid()),
                (uid, gid),
                "{} was left owned by {}:{} instead of {uid}:{gid}",
                path.display(),
                meta.uid(),
                meta.gid()
            );
        }
    }
}

#[test]
fn secret_trust_check_reports_sha256_and_audits_on_file_and_sqlite_and_refuses_non_recipient() {
    use ai6::directorates::q::sealing::Scope;
    use ai6::directorates::registry::backend::RegistryBackend;
    use ai6::directorates::registry::sealed::SealedExpect;
    use ai6::directorates::registry::store::FileRegistry;
    use sha2::Digest as _;
    use std::sync::Arc;

    const SECRET_NAME: &str = "deploy-token";
    const SECRET_VALUE: &str = "planted-check-value-0451";
    let expected_sha256: String = sha2::Sha256::digest(SECRET_VALUE.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();

    for backend in ["file", "sqlite"] {
        let dir = tempfile::tempdir().unwrap();
        let registry_location = match backend {
            "file" => "registry".to_owned(),
            "sqlite" => "sqlite:registry.db".to_owned(),
            _ => unreachable!(),
        };
        let host_a = dir.path().join("ai6.a.cfg");
        std::fs::write(
            &host_a,
            format!(
                "[station]\nstate_dir = \"state-a\"\nid = \"host-a\"\n[registry]\nlocation = \"{registry_location}\"\n"
            ),
        )
        .unwrap();
        let host_b = dir.path().join("ai6.b.cfg");
        std::fs::write(
            &host_b,
            format!(
                "[station]\nstate_dir = \"state-b\"\nid = \"host-b\"\n[registry]\nlocation = \"{registry_location}\"\n"
            ),
        )
        .unwrap();
        let uninitialized = dir.path().join("ai6.uninit.cfg");
        std::fs::write(
            &uninitialized,
            format!(
                "[station]\nstate_dir = \"state-uninit\"\nid = \"host-c\"\n[registry]\nlocation = \"{registry_location}\"\n"
            ),
        )
        .unwrap();

        let secret_trust = |args: &[&str]| {
            let output = ai6()
                .arg("secret-trust")
                .args(args)
                .output()
                .expect("the AI6 command should start");
            assert!(
                output.status.success(),
                "[{backend}] secret-trust {args:?} failed: {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).unwrap()
        };

        let root_key = dir.path().join("root.key");
        let root_pub = secret_trust(&["keygen", "--out", root_key.to_str().unwrap()])
            .trim()
            .to_owned();
        for state in ["state-a", "state-b"] {
            let state_dir = dir.path().join(state);
            std::fs::create_dir_all(&state_dir).unwrap();
            secret_trust(&[
                "pin",
                "--out",
                state_dir.join("sealing.trust").to_str().unwrap(),
                "--root",
                &root_pub,
            ]);
        }
        let certify = |cfg: &std::path::Path, station: &str, hq: bool| {
            let keys = secret_trust(&["station-keys", "--config", cfg.to_str().unwrap()]);
            let sealing_key = keys
                .lines()
                .find_map(|line| line.strip_prefix("sealing-key\t"))
                .expect("sealing-key")
                .to_owned();
            let signing_key = keys
                .lines()
                .find_map(|line| line.strip_prefix("signing-key\t"))
                .expect("signing-key")
                .to_owned();
            let mut args = vec![
                "certify-station",
                "--issuer",
                root_key.to_str().unwrap(),
                "--station",
                station,
                "--sealing-key",
                &sealing_key,
                "--signing-key",
                &signing_key,
                "--serial",
                "1",
                "--days",
                "30",
                "--publish",
                "--config",
                cfg.to_str().unwrap(),
            ];
            if hq {
                args.push("--headquarters");
            }
            secret_trust(&args);
        };
        certify(&host_a, "host-a", true);
        certify(&host_b, "host-b", false);

        let m_key = dir.path().join("m.key");
        let m_pub = secret_trust(&["keygen", "--out", m_key.to_str().unwrap()])
            .trim()
            .to_owned();
        let m_cert_json = secret_trust(&[
            "certify",
            "--root",
            root_key.to_str().unwrap(),
            "--subject",
            "m",
            "--key",
            &m_pub,
            "--purpose",
            "scope-key-records",
            "--purpose",
            "secret-requests",
            "--purpose",
            "station-sealing",
            "--serial",
            "1",
            "--days",
            "30",
        ]);
        let m_cert = dir.path().join("m.cert");
        std::fs::write(&m_cert, m_cert_json).unwrap();
        secret_trust(&[
            "seal-key",
            "--key",
            m_key.to_str().unwrap(),
            "--certificate",
            m_cert.to_str().unwrap(),
            "--station",
            "host-a",
            "--config",
            host_a.to_str().unwrap(),
        ]);

        // Seal the value only to host-a using the Station's vault directly against the Registry.
        let registry: Arc<dyn RegistryBackend> = match backend {
            "file" => Arc::new(FileRegistry::open(dir.path().join("registry"))),
            "sqlite" => Arc::new(
                ai6::directorates::registry::sql::SqlRegistry::open(&format!(
                    "sqlite:{}",
                    dir.path().join("registry.db").display()
                ))
                .unwrap(),
            ),
            _ => unreachable!(),
        };
        {
            let vault_a =
                ai6::open_sealing_vault(&dir.path().join("state-a"), &registry, "host-a").unwrap();
            let scope = Scope::operation("alpha").unwrap();
            vault_a
                .put_scope_key(
                    &scope,
                    &[ai6::directorates::q::sealing::Recipient::named("host-a")],
                    1_790_000_000.0,
                )
                .unwrap();
            vault_a
                .write_value(
                    SECRET_NAME,
                    &scope,
                    SECRET_VALUE,
                    SealedExpect::Absent,
                    1_790_000_000.0,
                )
                .unwrap();
        }

        // Authorized recipient host-a succeeds, prints scope/revision/sha256, never prints value,
        // and writes an audit entry.
        let check_a = ai6()
            .args(["secret-trust", "check", SECRET_NAME, "--config"])
            .arg(&host_a)
            .output()
            .unwrap();
        let out_a = String::from_utf8(check_a.stdout).unwrap();
        let err_a = String::from_utf8(check_a.stderr).unwrap();
        assert!(check_a.status.success(), "[{backend}] {out_a}{err_a}");
        assert!(
            out_a.contains("scope\toperation:alpha\n"),
            "[{backend}] {out_a}"
        );
        assert!(out_a.contains("revision\t1\n"), "[{backend}] {out_a}");
        assert!(
            out_a.contains(&format!("sha256\t{expected_sha256}\n")),
            "[{backend}] {out_a}"
        );
        assert!(
            !out_a.contains(SECRET_VALUE) && !err_a.contains(SECRET_VALUE),
            "[{backend}] secret value must never be printed: {out_a}{err_a}"
        );

        let audit = registry.list_audit(20).unwrap();
        let checked = audit
            .iter()
            .find(|entry| entry.action == "secret.check")
            .expect("secret.check audit record");
        assert_eq!(checked.resource.as_deref(), Some("station:host-a"));
        assert_eq!(checked.operation, "alpha");
        assert!(
            checked.target.contains(SECRET_NAME) && checked.target.contains(&expected_sha256),
            "{checked:?}"
        );
        assert!(!checked.target.contains(SECRET_VALUE), "{checked:?}");

        // Non-recipient host-b is refused and sees neither value nor hash.
        let check_b = ai6()
            .args(["secret-trust", "check", SECRET_NAME, "--config"])
            .arg(&host_b)
            .output()
            .unwrap();
        let out_b = String::from_utf8(check_b.stdout).unwrap();
        let err_b = String::from_utf8(check_b.stderr).unwrap();
        assert!(
            !check_b.status.success(),
            "[{backend}] non-recipient should fail: {out_b}{err_b}"
        );
        assert!(
            err_b.contains("not sealed to this Station"),
            "[{backend}] {err_b}"
        );
        assert!(
            !out_b.contains(SECRET_VALUE)
                && !err_b.contains(SECRET_VALUE)
                && !out_b.contains(&expected_sha256)
                && !err_b.contains(&expected_sha256),
            "[{backend}] {out_b}{err_b}"
        );

        // An uninitialized host without the Station's sealing key is refused and creates no key.
        let check_uninit = ai6()
            .args(["secret-trust", "check", SECRET_NAME, "--config"])
            .arg(&uninitialized)
            .output()
            .unwrap();
        assert!(
            !check_uninit.status.success(),
            "[{backend}] uninitialized host should fail"
        );
        assert!(!dir.path().join("state-uninit/sealing.key").exists());
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// A Station of a test: its bootstrap file, its peer address and the process serving them.
struct PeerStation {
    config: std::path::PathBuf,
    peer: String,
    root: tempfile::TempDir,
    _serving: Running,
}

fn peer_station(extra: &str) -> PeerStation {
    peer_station_with("", extra)
}

fn peer_station_with(station_settings: &str, extra: &str) -> PeerStation {
    // A port found free can be taken before the Station binds it (another test binary, another
    // process): a Station that exits at start, or a listener that is not its own, is tried again
    // on fresh ports.
    for _ in 0..8 {
        let root = tempfile::tempdir().unwrap();
        let (api, peer) = (free_port(), free_port());
        if api == peer {
            continue;
        }
        let config = bootstrap(
            root.path(),
            &format!(
                "{station_settings}listen = \"127.0.0.1:{api}\"\n[station.peers]\nlisten = \"127.0.0.1:{peer}\"\n{extra}"
            ),
        );
        let log = std::fs::File::create(root.path().join("station.log")).unwrap();
        let mut serving = Running(
            ai6()
                .args(["serve", "--config"])
                .arg(&config)
                .stdin(std::process::Stdio::null())
                .stdout(log.try_clone().unwrap())
                .stderr(log)
                .spawn()
                .expect("the AI6 command should start"),
        );
        let address = format!("127.0.0.1:{peer}");
        let listening = until("the peer listener to accept or the Station to exit", || {
            if serving.0.try_wait().ok().flatten().is_some() {
                return Some(false);
            }
            std::net::TcpStream::connect(&address).ok().map(|_| true)
        });
        if listening && serving.0.try_wait().ok().flatten().is_none() {
            return PeerStation {
                config,
                peer: address,
                root,
                _serving: serving,
            };
        }
    }
    panic!("no Station kept the ports it was given in eight tries");
}

/// `ai6 peer ARGS --config CONFIG`: whether it succeeded, what it printed and what it said.
fn peer(station: &PeerStation, args: &[&str]) -> (bool, String, String) {
    let output = ai6()
        .arg("peer")
        .args(args)
        .arg("--config")
        .arg(&station.config)
        .output()
        .expect("the AI6 command should start");
    (
        output.status.success(),
        text(&output.stdout),
        text(&output.stderr),
    )
}

fn id_of(station: &PeerStation) -> String {
    let output = ai6()
        .args(["identity", "--config"])
        .arg(&station.config)
        .output()
        .unwrap();
    text(&output.stdout).trim().to_owned()
}

fn link_in(printed: &str) -> String {
    printed
        .lines()
        .find(|line| line.starts_with("ai6-join:"))
        .expect("the link is printed")
        .to_owned()
}

/// The code a device-flow joiner showed on standard error: eight capital letters.
fn code_in(shown: &str) -> Option<String> {
    shown
        .split_whitespace()
        .find(|word| word.len() == 8 && word.chars().all(|c| c.is_ascii_uppercase()))
        .map(str::to_owned)
}

/// A device-flow `ai6 peer join` of `joiner` for the Station `inviter`, running.
fn device_joiner(
    inviter: &PeerStation,
    joiner: &PeerStation,
    inviter_id: &str,
) -> (Running, String) {
    let open = format!("ai6-join:{inviter_id}@{}", inviter.peer);
    let err = joiner.root.path().join("join.err");
    let mut waiting = Running(
        ai6()
            .args(["peer", "join", &open, "--label", "lab Station", "--config"])
            .arg(&joiner.config)
            .stdout(std::process::Stdio::null())
            .stderr(std::fs::File::create(&err).unwrap())
            .spawn()
            .unwrap(),
    );
    let code = until("the joiner to show its code", || {
        let shown = std::fs::read_to_string(&err).unwrap_or_default();
        if waiting.0.try_wait().ok().flatten().is_some() {
            panic!("the joiner ended before it showed a code: {shown}");
        }
        code_in(&shown)
    });
    (waiting, code)
}

#[test]
fn two_serving_stations_pair_by_invitation_and_then_speak_ai6_station_1_pinned_both_ways() {
    let (inviter, joiner) = (peer_station(""), peer_station(""));
    let (inviter_id, joiner_id) = (id_of(&inviter), id_of(&joiner));
    assert_ne!(inviter_id, joiner_id);

    // Strangers: the strict protocol refuses both ways.
    assert!(!peer(&joiner, &["ping", &inviter_id, &inviter.peer]).0);
    assert!(!peer(&inviter, &["ping", &joiner_id, &joiner.peer]).0);

    let (ok, made, said) = peer(&inviter, &["invite", "--label", "the test"]);
    assert!(ok, "{said}");
    let link = link_in(&made);
    assert!(link.contains(&inviter_id), "{link}");
    assert!(link.ends_with(&format!("@{}", inviter.peer)), "{link}");
    assert!(
        !said.contains("ai6-join"),
        "the secret is on standard output only"
    );

    let (ok, joined, said) = peer(&joiner, &["join", &link]);
    assert!(ok, "{joined} {said}");
    assert!(joined.contains(&inviter_id), "{joined}");
    let (ok, hello, said) = peer(&joiner, &["ping", &inviter_id, &inviter.peer]);
    assert!(ok && hello.trim() == "ai6-station/1", "{hello} {said}");
    let (ok, hello, said) = peer(&inviter, &["ping", &joiner_id, &joiner.peer]);
    assert!(ok && hello.trim() == "ai6-station/1", "{hello} {said}");

    // The invitation had one use.
    let third = peer_station("");
    let (ok, _, said) = peer(&third, &["join", &link]);
    assert!(!ok && said.contains("not the one it holds"), "{said}");
}

#[test]
fn a_serving_station_refuses_a_wrong_secret_and_an_expired_invitation() {
    let (inviter, joiner) = (peer_station(""), peer_station(""));
    let inviter_id = id_of(&inviter);
    let (_, made, _) = peer(&inviter, &["invite"]);
    let real = link_in(&made);
    // The same inviter, another secret.
    let wrong = format!("ai6-join:{inviter_id}/{}@{}", "A".repeat(52), inviter.peer);
    let (ok, _, said) = peer(&joiner, &["join", &wrong]);
    assert!(!ok && said.contains("not the one it holds"), "{said}");
    assert!(
        !peer(&joiner, &["ping", &inviter_id, &inviter.peer]).0,
        "a refused joiner pins nothing"
    );

    let (_, made, _) = peer(&inviter, &["invite", "--valid-for", "1"]);
    let short = link_in(&made);
    std::thread::sleep(std::time::Duration::from_millis(1600));
    let (ok, _, said) = peer(&joiner, &["join", &short]);
    assert!(!ok && said.contains("expired"), "{said}");
    // The first invitation is untouched by either refusal.
    assert!(peer(&joiner, &["join", &real]).0);
}

#[test]
fn a_device_flow_joiner_waits_for_the_operator_at_the_serving_station() {
    let (inviter, joiner) = (peer_station(""), peer_station(""));
    let (inviter_id, joiner_id) = (id_of(&inviter), id_of(&joiner));
    let (mut waiting, code) = device_joiner(&inviter, &joiner, &inviter_id);

    let (ok, shown, said) = peer(&inviter, &["pending", &code]);
    assert!(ok, "{said}");
    assert!(shown.contains(&joiner_id), "{shown}");
    assert!(shown.contains("lab Station"), "{shown}");
    assert!(
        !peer(&joiner, &["ping", &inviter_id, &inviter.peer]).0,
        "not yet"
    );

    let (ok, approved, said) = peer(&inviter, &["approve", &code]);
    assert!(ok, "{said}");
    assert!(approved.contains(&joiner_id), "{approved}");
    let finished = until("the joiner to finish", || {
        waiting.0.try_wait().ok().flatten()
    });
    assert!(finished.success());
    assert!(peer(&joiner, &["ping", &inviter_id, &inviter.peer]).0);
    assert!(peer(&inviter, &["ping", &joiner_id, &joiner.peer]).0);
}

#[test]
fn a_denied_device_flow_joiner_and_a_pin_turned_off_pin_nothing() {
    let (inviter, joiner) = (peer_station(""), peer_station(""));
    let (inviter_id, joiner_id) = (id_of(&inviter), id_of(&joiner));
    let (mut waiting, code) = device_joiner(&inviter, &joiner, &inviter_id);
    let (ok, _, said) = peer(&inviter, &["deny", &code]);
    assert!(ok, "{said}");
    let finished = until("the joiner to be told", || {
        waiting.0.try_wait().ok().flatten()
    });
    assert!(!finished.success());
    assert!(!peer(&joiner, &["ping", &inviter_id, &inviter.peer]).0);
    assert!(!peer(&inviter, &["ping", &joiner_id, &joiner.peer]).0);

    // PIN pairing is off by default, at both ends of the command.
    let (ok, _, said) = peer(&inviter, &["pin"]);
    assert!(!ok && said.contains("off"), "{said}");
    let (ok, _, said) = peer(&joiner, &["join", "--pin", "123456", &inviter.peer]);
    assert!(!ok && said.contains("turned off"), "{said}");
}

#[test]
fn a_serving_station_applies_station_record_pairing_changes_live_without_restart() {
    let (inviter, joiner) = (peer_station("[provider]\npoll = 0.1\n"), peer_station(""));
    let (inviter_id, joiner_id) = (id_of(&inviter), id_of(&joiner));
    let (ok, _, said) = peer(&inviter, &["pin"]);
    assert!(!ok && said.contains("station"), "{said}");

    // Enable PIN pairing live in the station record without restarting `ai6 serve`.
    let station_file = inviter.root.path().join("station.toml");
    std::fs::write(&station_file, "[peers]\npin = true\n").unwrap();
    let pin_shown = until("the running Station to reload [peers] pin = true", || {
        let (ok, shown, _) = peer(&inviter, &["pin"]);
        if !ok {
            return None;
        }
        shown
            .split_whitespace()
            .find(|word| word.len() == 6 && word.chars().all(|c| c.is_ascii_digit()))
            .map(str::to_owned)
    });
    let (ok, joined, said) = peer(&joiner, &["join", "--pin", &pin_shown, &inviter.peer]);
    assert!(ok, "{joined} {said}");
    assert!(peer(&joiner, &["ping", &inviter_id, &inviter.peer]).0);
    assert!(peer(&inviter, &["ping", &joiner_id, &joiner.peer]).0);

    let log = std::fs::read_to_string(inviter.root.path().join("station.log")).unwrap_or_default();
    assert!(log.contains("station.peers.pin = true"), "{log}");
    assert!(
        log.contains("restarted for updated pairing settings"),
        "{log}"
    );
}

#[test]
fn two_ai6_serve_processes_enroll_via_the_station_pairing_relay_and_speak_ai6_station_1() {
    use std::io::{Read as _, Write as _};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };

    let gateway = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    gateway.set_nonblocking(true).unwrap();
    let gw_addr = gateway.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let sent = Arc::new(AtomicBool::new(false));
    let (answer_tx, answer_rx) = mpsc::channel();

    let stop_srv = stop.clone();
    let sent_srv = sent.clone();
    let srv = std::thread::spawn(move || {
        while !stop_srv.load(Ordering::Relaxed) {
            let Ok((mut stream, _)) = gateway.accept() else {
                std::thread::sleep(std::time::Duration::from_millis(10));
                continue;
            };
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
            let mut raw = Vec::new();
            let mut buf = [0_u8; 4096];
            let mut expected_end = None;
            loop {
                match stream.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        raw.extend_from_slice(&buf[..n]);
                        if expected_end.is_none()
                            && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            let head = String::from_utf8_lossy(&raw[..pos]);
                            let len = head
                                .lines()
                                .find_map(|line| {
                                    let (k, v) = line.split_once(':')?;
                                    k.eq_ignore_ascii_case("content-length")
                                        .then(|| v.trim().parse::<usize>().ok())?
                                })
                                .unwrap_or(0);
                            expected_end = Some(pos + 4 + len);
                        }
                        if let Some(end) = expected_end
                            && raw.len() >= end
                        {
                            break;
                        }
                    }
                }
            }
            let text = String::from_utf8_lossy(&raw);
            let first_line = text.lines().next().unwrap_or("");
            let body = text.split_once("\r\n\r\n").map_or("", |(_, b)| b);
            let (status, resp_body) = if first_line
                .starts_with("GET /v1/station/pairing/next?station=inviter")
                && !sent_srv.swap(true, Ordering::SeqCst)
            {
                let req = serde_json::json!({
                    "id": "pair-req-1",
                    "station": "inviter",
                    "action": { "kind": "invite", "uses": 1, "valid_for": "1h" }
                });
                ("200 OK", req.to_string())
            } else if first_line.starts_with("POST /v1/station/pairing/pair-req-1/result") {
                let _ = answer_tx.send(body.to_owned());
                ("204 No Content", String::new())
            } else {
                ("204 No Content", String::new())
            };
            let reply = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                resp_body.len()
            );
            let _ = stream.write_all(reply.as_bytes());
        }
    });

    let token = "test-station-channel-token-with-more-than-32-bytes";
    let registry = tempfile::tempdir().unwrap();
    let location = serde_json::to_string(registry.path()).unwrap();
    let settings = format!(
        "[registry]\nlocation = {location}\n[unex]\nurl = \"http://{gw_addr}\"\n\
         station_token = {{ provider = \"inline\", value = \"{token}\" }}\n"
    );
    let inviter = peer_station_with("id = \"inviter\"\n", &settings);
    let joiner = peer_station_with("id = \"joiner\"\n", &settings);

    let answer_json = answer_rx
        .recv_timeout(std::time::Duration::from_secs(15))
        .expect("the serving inviter must answer the invitation relay");
    let answer: serde_json::Value = serde_json::from_str(&answer_json).unwrap();
    assert_eq!(
        answer["status"], 200,
        "pairing relay refused the invitation"
    );
    let link = answer["payload"]["link"].as_str().unwrap().to_owned();
    assert!(link.starts_with("ai6-join:"));

    let (ok, joined, said) = peer(&joiner, &["join", &link]);
    assert!(ok, "joiner failed: {joined} {said}");
    let (inviter_id, joiner_id) = (id_of(&inviter), id_of(&joiner));
    assert!(peer(&joiner, &["ping", &inviter_id, &inviter.peer]).0);
    assert!(peer(&inviter, &["ping", &joiner_id, &joiner.peer]).0);

    use ai6::StationStore as _;
    let registry = ai6::FileRegistry::open(registry.path());
    until("both Stations to check in to the shared Registry", || {
        let seen = registry.stations(std::time::Duration::from_secs(60)).ok()?;
        (seen.iter().any(|item| item.station() == "inviter")
            && seen.iter().any(|item| item.station() == "joiner"))
        .then_some(())
    });

    stop.store(true, Ordering::Relaxed);
    let _ = srv.join();
}

#[test]
fn secret_trust_rotation_preserves_the_live_certificate_until_the_gateway_verifies_the_replacement()
{
    use ai6::directorates::q::sealing::{
        Certificate, STATION_PROOF_HEADER, SealingKey, SigningKey, StationCertificate, Trust,
        TrustFile, create_private_file, publish_station_certificate, station_certificate,
    };
    use ai6::directorates::registry::backend::AuditStore;
    use std::io::{BufRead as _, BufReader, Write as _};

    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    std::fs::create_dir(&state).unwrap();
    let gateway = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = gateway.local_addr().unwrap();
    let config = bootstrap(
        dir.path(),
        &format!(
            "id = \"rotation\"\n[registry]\nlocation = \"registry\"\n[unex]\nurl = \"http://{origin}\"\n\
             station_token = {{ provider = \"inline\", value = \"unused-test-token\" }}\n"
        ),
    );
    let root = SigningKey::generate();
    let key = SealingKey::open_or_create(&state.join("sealing.key")).unwrap();
    let signing = SigningKey::open_or_create(&state.join("sealing.sign")).unwrap();
    TrustFile {
        roots: vec![root.public_key().to_text()],
        ..Default::default()
    }
    .save(&state.join("sealing.trust"))
    .unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64();
    let cert = |serial| StationCertificate {
        certificate: Certificate::issue_station(
            &root,
            "rotation",
            &key.public_key().to_text(),
            &signing.public_key(),
            false,
            serial,
            (now - 60.0, now + 3600.0),
        ),
        issuer: None,
    };
    let first = cert(1);
    let next = cert(2);
    let local = state.join("sealing.cert");
    let candidate = dir.path().join("candidate.cert");
    create_private_file(&local, first.to_json().as_bytes()).unwrap();
    create_private_file(&candidate, next.to_json().as_bytes()).unwrap();
    let registry = ai6::FileRegistry::open(dir.path().join("registry"));
    publish_station_certificate(&registry, &first, "rotation", now).unwrap();

    let trust = Trust::strict(vec![root.public_key()]);
    gateway.set_nonblocking(true).unwrap();
    let verify = std::thread::spawn(move || {
        for reply in [
            ("401 Unauthorized", "{}"),
            ("200 OK", r#"{"station_id":"rotation","serial":2}"#),
        ] {
            let mut conn = until("the certificate verification request", || {
                gateway.accept().ok().map(|(conn, _)| conn)
            });
            conn.set_read_timeout(Some(std::time::Duration::from_secs(2)))
                .unwrap();
            let mut lines = BufReader::new(&conn).lines();
            assert_eq!(
                lines.next().unwrap().unwrap(),
                "GET /v1/station/credential HTTP/1.1"
            );
            let mut verified = false;
            for line in lines {
                let line = line.unwrap();
                if line.is_empty() {
                    break;
                }
                let (name, value) = line.split_once(':').unwrap();
                assert!(
                    !name.eq_ignore_ascii_case("authorization"),
                    "a candidate must prove itself"
                );
                if name.eq_ignore_ascii_case(STATION_PROOF_HEADER) {
                    let identity = trust
                        .verify_station_proof(value.trim(), "GET", "/v1/station/credential", now)
                        .unwrap();
                    assert_eq!(
                        (identity.station.as_str(), identity.serial),
                        ("rotation", 2)
                    );
                    verified = true;
                }
            }
            assert!(verified);
            write!(
                conn, "HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                reply.0, reply.1.len(), reply.1
            ).unwrap();
        }
    });
    let rotate = || {
        ai6()
            .args(["secret-trust", "rotate-station", "--certificate"])
            .arg(&candidate)
            .arg("--config")
            .arg(&config)
            .output()
            .unwrap()
    };
    let refused = rotate();
    assert!(!refused.status.success());
    assert!(text(&refused.stderr).contains("Universal Exports did not verify"));
    assert_eq!(std::fs::read_to_string(&local).unwrap(), first.to_json());
    assert_eq!(
        station_certificate(&registry, "rotation").unwrap(),
        Some(first)
    );
    assert!(registry.list_audit(10).unwrap().is_empty());

    let activated = rotate();
    assert!(activated.status.success(), "{}", text(&activated.stderr));
    verify.join().unwrap();
    assert_eq!(std::fs::read_to_string(&local).unwrap(), next.to_json());
    assert_eq!(
        station_certificate(&registry, "rotation").unwrap(),
        Some(next)
    );
    let events = registry.list_audit(10).unwrap();
    let actions: Vec<&str> = events.iter().map(|entry| entry.action.as_str()).collect();
    assert_eq!(events.len(), 2, "{actions:?}");
    assert!(
        actions.contains(&"station.certificate.activate.intent"),
        "{actions:?}"
    );
    assert!(
        actions.contains(&"station.certificate.activated"),
        "{actions:?}"
    );
    assert!(events.iter().all(|entry| entry.target == "serial 2"));
}

#[test]
fn secret_trust_revoke_refuses_the_current_serial_unless_forced() {
    use ai6::directorates::q::sealing::{
        Certificate, SealingKey, SigningKey, StationCertificate, TrustFile, create_private_file,
        previous_station_certificate, publish_station_certificate,
    };

    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    std::fs::create_dir(&state).unwrap();
    let config = bootstrap(
        dir.path(),
        "id = \"revguard\"\n[registry]\nlocation = \"registry\"\n",
    );
    let root_key = dir.path().join("root.key");
    let root = String::from_utf8(
        ai6()
            .args(["secret-trust", "keygen", "--out"])
            .arg(&root_key)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let _ = root.trim();
    let root_parsed = SigningKey::open_existing(&root_key).unwrap();
    let key = SealingKey::open_or_create(&state.join("sealing.key")).unwrap();
    let signing = SigningKey::open_or_create(&state.join("sealing.sign")).unwrap();
    TrustFile {
        roots: vec![root_parsed.public_key().to_text()],
        ..Default::default()
    }
    .save(&state.join("sealing.trust"))
    .unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64();
    let first = StationCertificate {
        certificate: Certificate::issue_station(
            &root_parsed,
            "revguard",
            &key.public_key().to_text(),
            &signing.public_key(),
            false,
            1,
            (now - 60.0, now + 3600.0),
        ),
        issuer: None,
    };
    let registry = ai6::FileRegistry::open(dir.path().join("registry"));
    create_private_file(&state.join("sealing.cert"), first.to_json().as_bytes()).unwrap();
    publish_station_certificate(&registry, &first, "revguard", now).unwrap();

    let run_revoke = |extra: &[&str]| {
        ai6()
            .args(["secret-trust", "revoke", "--root"])
            .arg(&root_key)
            .args([
                "--subject",
                "station:revguard",
                "--serial",
                "1",
                "--publish",
                "--config",
            ])
            .arg(&config)
            .args(extra)
            .output()
            .unwrap()
    };
    let refused = run_revoke(&[]);
    assert!(!refused.status.success());
    let err = text(&refused.stderr);
    assert!(
        err.contains("serial 1") && err.contains("revguard"),
        "{err}"
    );

    let forced = run_revoke(&["--force"]);
    assert!(forced.status.success(), "{}", text(&forced.stderr));
    assert_eq!(
        previous_station_certificate(&registry, "revguard").unwrap(),
        None
    );
}

/// A Station certificate that names a prompt key is a floor: a certificate for the same Station
/// without one is refused by every host that saw it. `certify-station` says so before it makes one,
/// when the Registry it is pointed at holds the certificate that names the key.
#[test]
fn certify_station_will_not_drop_a_prompt_key_the_registry_names_unless_told_to() {
    let dir = tempfile::tempdir().unwrap();
    let host = bootstrap(
        dir.path(),
        "id = \"host-a\"\n[registry]\nlocation = \"registry\"\n",
    );
    let run = |args: &[&str]| {
        let output = ai6()
            .arg("secret-trust")
            .args(args)
            .output()
            .expect("the AI6 command should start");
        (
            output.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ),
        )
    };
    let root_key = dir.path().join("root.key");
    let (ok, root_pub) = run(&["keygen", "--out", root_key.to_str().unwrap()]);
    assert!(ok, "{root_pub}");
    std::fs::create_dir_all(dir.path().join("state")).unwrap();
    let trust = dir.path().join("state").join("sealing.trust");
    let (ok, text) = run(&[
        "pin",
        "--out",
        trust.to_str().unwrap(),
        "--root",
        root_pub.trim(),
    ]);
    assert!(ok, "{text}");
    let (ok, keys) = run(&["station-keys", "--config", host.to_str().unwrap()]);
    assert!(ok, "{keys}");
    let key = |name: &str| {
        keys.lines()
            .find_map(|line| line.strip_prefix(&format!("{name}\t")))
            .unwrap_or_else(|| panic!("{name} in {keys}"))
            .to_owned()
    };
    let (sealing, signing, prompt) = (key("sealing-key"), key("signing-key"), key("prompt-key"));
    assert!(prompt.starts_with("p256:"), "{prompt}");
    let certify = |serial: &str, extra: &[&str], publish: bool| {
        let mut args = vec![
            "certify-station",
            "--issuer",
            root_key.to_str().unwrap(),
            "--station",
            "host-a",
            "--sealing-key",
            &sealing,
            "--signing-key",
            &signing,
            "--serial",
            serial,
            "--days",
            "30",
        ];
        args.extend_from_slice(extra);
        if publish {
            args.extend_from_slice(&["--publish", "--config", host.to_str().unwrap()]);
        }
        run(&args)
    };

    // Nothing is named yet, so a certificate without a prompt key is the first.
    let (ok, text) = certify("1", &[], true);
    assert!(ok, "{text}");
    let (ok, text) = certify("2", &["--prompt-key", &prompt], true);
    assert!(ok, "{text}");

    let (ok, text) = certify("3", &[], true);
    assert!(!ok, "{text}");
    assert!(
        text.contains("names a prompt key") && text.contains("--drop-prompt-key"),
        "{text}"
    );
    // Keeping it, or saying so, goes through; a host the Registry is not read from is not asked.
    let (ok, text) = certify("3", &["--prompt-key", &prompt], true);
    assert!(ok, "{text}");
    let (ok, text) = certify("4", &[], false);
    assert!(ok, "{text}");
    let (ok, text) = certify("4", &["--drop-prompt-key"], true);
    assert!(ok, "{text}");
    // The Registry's certificate names none now, so nothing is dropped.
    let (ok, text) = certify("5", &[], true);
    assert!(ok, "{text}");
}
