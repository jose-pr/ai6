//! `ai6.cfg`: format by extension and first line, search order, unknown keys and weakenings.

use std::path::{Path, PathBuf};
use std::process::Command;

use ai6::bootstrap::{Bootstrap, SearchPath, SecretRef, read_ca_file};

fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path
}

fn read(text: &str) -> Result<Bootstrap, String> {
    let dir = tempfile::tempdir().unwrap();
    Bootstrap::read(&write(dir.path(), "ai6.cfg", text)).map_err(|error| error.to_string())
}

#[test]
fn a_cfg_file_with_no_format_line_reads_as_toml() {
    let read =
        read("[station]\nid = \"hq-1\"\nlisten = \"127.0.0.1:7181\"\n[provider]\npoll = 0.5\n")
            .unwrap();
    assert_eq!(read.station.id.as_deref(), Some("hq-1"));
    assert_eq!(read.station.listen, Some("127.0.0.1:7181".parse().unwrap()));
    assert_eq!(read.provider.poll().as_millis(), 500);
}

#[test]
fn each_extension_reads_its_own_format() {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in [
        ("ai6.toml", "[station]\nid = \"hq-1\"\n"),
        ("ai6.json", "{\"station\": {\"id\": \"hq-1\"}}\n"),
        ("ai6.yaml", "station:\n  id: hq-1\n"),
        ("ai6.yml", "station:\n  id: hq-1\n"),
    ] {
        let read = Bootstrap::read(&write(dir.path(), name, text)).unwrap();
        assert_eq!(read.station.id.as_deref(), Some("hq-1"), "{name}");
    }
    let refused = Bootstrap::read(&write(dir.path(), "ai6.ini", "station = 1\n")).unwrap_err();
    assert!(
        refused.to_string().contains("cfg, toml, json, yaml, yml"),
        "{refused}"
    );
}

#[test]
fn a_first_line_names_the_format() {
    for text in [
        "#!json\n{\"station\": {\"id\": \"hq-1\"}}\n",
        "#!/usr/bin/env yaml\nstation:\n  id: hq-1\n",
        "#!yml\nstation:\n  id: hq-1\n",
        "%YAML 1.2\n---\nstation:\n  id: hq-1\n",
    ] {
        assert_eq!(
            read(text).unwrap().station.id.as_deref(),
            Some("hq-1"),
            "{text}"
        );
    }
}

#[test]
fn an_unknown_format_name_lists_the_known_ones() {
    let refused = read("#!ini\n[station]\nid = hq-1\n").unwrap_err();
    for format in ["json", "toml", "yaml"] {
        assert!(refused.contains(format), "{refused}");
    }
}

#[test]
fn nothing_is_guessed_from_content() {
    let refused = read("{\"station\": {\"id\": \"hq-1\"}}\n").unwrap_err();
    assert!(
        refused.contains("toml"),
        "a brace does not make JSON: {refused}"
    );
}

#[test]
fn an_unknown_key_is_refused_by_name() {
    let refused = read("config_dir = \"/etc\"\n").unwrap_err();
    assert!(refused.contains("config_dir"), "{refused}");
    let refused = read("[station]\nid = \"hq-1\"\nconfig_dir = \"/etc\"\n").unwrap_err();
    assert!(refused.contains("station.config_dir"), "{refused}");
    let refused = read("[provider]\nlocation = \"x\"\npassword_file = \"p\"\n").unwrap_err();
    assert!(refused.contains("password_file"), "{refused}");
    for moved in [
        "invitation = false",
        "device = false",
        "pin = true",
        "pin_ttl = 600",
        "device_ttl = 600",
        "pin_attempts = 2",
        "max_connections = 10",
        "handshake_timeout = 5",
    ] {
        let key = moved.split('=').next().unwrap().trim();
        let refused = read(&format!("[station.peers]\n{moved}\n")).unwrap_err();
        assert!(refused.contains(key), "{moved}: {refused}");
    }
}

#[test]
fn relative_paths_are_beside_the_file_and_defaults_follow_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(
        dir.path(),
        "ai6.cfg",
        "[provider]\npassword = { provider = \"file\", key = \"db-password\" }\n\
         [station]\nstate_dir = \"state\"\n[station.plugins]\npaths = [\"plugins\"]\n",
    );
    let located = Bootstrap::find(Some(&path)).unwrap();
    assert_eq!(located.state_dir().unwrap(), dir.path().join("state"));
    assert_eq!(
        located.provider_location().unwrap(),
        dir.path().display().to_string(),
        "the provider defaults to the file's directory"
    );
    assert_eq!(
        located.registry_location().unwrap(),
        dir.path()
            .join("state")
            .join("registry")
            .display()
            .to_string()
    );
    assert_eq!(located.identity_dir().unwrap(), dir.path().join("state"));
    assert_eq!(located.secrets_dir().unwrap(), dir.path().join("secrets"));
    assert_eq!(
        located.value.station.plugins.paths,
        [dir.path().join("plugins")]
    );
    assert_eq!(
        located.value.provider.password,
        Some(SecretRef::file(
            dir.path().join("db-password").to_string_lossy()
        ))
    );
    assert!(located.weakenings().is_empty());
}

#[test]
fn a_sql_provider_is_the_registry_unless_one_is_named() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(
        dir.path(),
        "ai6.cfg",
        "[provider]\nlocation = \"postgres://db.example/ai6\"\npassword = { provider = \"env\", key = \"PGPASS\" }\n",
    );
    let located = Bootstrap::find(Some(&path)).unwrap();
    assert_eq!(
        located.registry_location().unwrap(),
        "postgres://db.example/ai6"
    );
    assert_eq!(located.registry_password(), Some(&SecretRef::env("PGPASS")));
    assert_eq!(located.value.registry.headquarters_lease().as_secs(), 60);
}

#[test]
fn an_inline_or_environment_secret_is_reported_as_a_weakening() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(
        dir.path(),
        "ai6.cfg",
        "[provider]\nlocation = \"sqlite:ai6.db\"\npassword = { provider = \"inline\", value = \"hunter2\" }\n\
         [unex]\nurl = \"https://unex.example\"\nstation_token = { provider = \"env\", key = \"UNEX_TOKEN\" }\n",
    );
    let located = Bootstrap::find(Some(&path)).unwrap();
    let weakenings = located.weakenings();
    assert_eq!(weakenings.len(), 2, "{weakenings:?}");
    assert!(weakenings[0].contains("provider password") && weakenings[0].contains("inline"));
    assert!(weakenings[1].contains("UNEX_TOKEN"));
    assert!(
        !format!("{located:?}").contains("hunter2"),
        "a value is never shown"
    );
}

#[test]
fn limits_in_the_file_are_refused_naming_the_record_that_replaced_them() {
    for text in [
        "[registry]\nlocation = \"registry\"\n[registry.limits.runs]\nrecords = 2\n",
        "[provider]\nloadout_bytes = 2097152\n",
        "[provider]\nreplace_retry = 9\n",
    ] {
        let refused = read(text).unwrap_err();
        assert!(
            refused.contains("the `registry` record"),
            "{text:?}: {refused}"
        );
    }
    let json = Bootstrap::read(&write(
        tempfile::tempdir().unwrap().path(),
        "ai6.json",
        "{\"registry\": {\"limits\": {\"cables\": {\"max_ttl\": null}}}}",
    ))
    .unwrap_err();
    assert!(json.to_string().contains("the `registry` record"), "{json}");
    let kept = read(
        "[provider]\nlocation = \"configuration\"\npassword = { provider = \"env\", key = \"X\" }\n\
         poll = 3\n[registry]\nlocation = \"registry\"\nheadquarters_lease = 30\n\
         sqlite_busy_timeout = 60\n",
    )
    .unwrap();
    assert_eq!(kept.registry.sqlite_busy_timeout().as_secs(), 60);
    assert_eq!(
        kept.registry.headquarters_lease().as_secs(),
        30,
        "the bootstrap keeps what a host needs to reach the Registry"
    );
}

#[test]
fn a_station_whose_file_holds_registry_limits_does_not_start() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(
        dir.path(),
        "ai6.cfg",
        "[registry.limits.runs]\nrecords = 2\n",
    );
    let output = ai6()
        .args(["serve", "--listen", "127.0.0.1:0", "--config"])
        .arg(&path)
        .arg("--state-dir")
        .arg(dir.path().join("state"))
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(!output.status.success(), "{said}");
    assert!(said.contains("the `registry` record"), "{said}");
    assert!(said.contains("[registry.limits]"), "{said}");
}

#[test]
fn a_weaker_sqlite_wait_is_reported_as_a_weakening() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(
        dir.path(),
        "ai6.cfg",
        "[registry]\nsqlite_busy_timeout = 60\n",
    );
    let located = Bootstrap::find(Some(&path)).unwrap();
    assert_eq!(
        located.weakenings(),
        ["registry.sqlite_busy_timeout 60 is looser than the default 30"]
    );
}

#[test]
fn the_search_takes_the_first_place_that_has_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let [explicit, named, user, system] = ["explicit", "named", "user", "system"].map(|name| {
        let dir = dir.path().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        write(&dir, "ai6.cfg", &format!("[station]\nid = \"{name}\"\n"))
    });
    let search = |explicit: Option<&Path>, named: Option<&Path>| SearchPath {
        explicit: explicit.map(Path::to_path_buf),
        variable: named.map(|path| ("AI6_CONFIG".to_owned(), path.to_path_buf())),
        candidates: vec![user.clone(), system.clone()],
    };
    let station = |search: SearchPath| {
        Bootstrap::find_in(&search)
            .unwrap()
            .value
            .station
            .id
            .unwrap()
    };
    assert_eq!(station(search(Some(&explicit), Some(&named))), "explicit");
    assert_eq!(station(search(None, Some(&named))), "named");
    assert_eq!(station(search(None, None)), "user");
    std::fs::remove_file(&user).unwrap();
    assert_eq!(station(search(None, None)), "system");
    std::fs::remove_file(&system).unwrap();
    let none = Bootstrap::find_in(&search(None, None)).unwrap();
    assert!(none.path.is_none() && none.value.station.id.is_none());

    let missing = dir.path().join("absent.cfg");
    for refused in [search(Some(&missing), None), search(None, Some(&missing))] {
        let error = Bootstrap::find_in(&refused).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        assert!(error.to_string().contains("absent.cfg"), "{error}");
    }
}

fn ai6() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ai6"));
    command.env_remove("AI6_CONFIG");
    command
}

/// The PEM of a new self-signed certificate authority.
fn ca_pem() -> String {
    let key = rcgen::KeyPair::generate().unwrap();
    let mut parameters = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    parameters.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    parameters.self_signed(&key).unwrap().pem()
}

#[test]
fn a_ca_file_gives_each_certificate_and_is_a_weakening_only_when_set() {
    let dir = tempfile::tempdir().unwrap();
    let two = format!("# the chain\n{}{}", ca_pem(), ca_pem());
    let chain = write(dir.path(), "chain.pem", &two);
    let certificates = read_ca_file(&chain).unwrap();
    assert_eq!(certificates.len(), 2);
    assert_ne!(certificates[0], certificates[1]);

    let path = write(
        dir.path(),
        "ai6.cfg",
        "[unex]\nurl = \"https://unex.example\"\nca_file = \"chain.pem\"\n",
    );
    let located = Bootstrap::find(Some(&path)).unwrap();
    assert_eq!(located.value.unex.ca_file.as_deref(), Some(chain.as_path()));
    assert!(
        located.weakenings().iter().any(|w| w.contains("ca_file")),
        "{:?}",
        located.weakenings()
    );

    let path = write(
        dir.path(),
        "plain.cfg",
        "[unex]\nurl = \"https://unex.example\"\n",
    );
    assert_eq!(
        Bootstrap::find(Some(&path)).unwrap().weakenings(),
        Vec::<String>::new()
    );
}

#[test]
fn a_ca_file_that_trusts_nothing_is_refused_naming_it() {
    let dir = tempfile::tempdir().unwrap();
    let key = rcgen::KeyPair::generate().unwrap().serialize_pem();
    let not_x509 = "-----BEGIN CERTIFICATE-----\nAQIDBA==\n-----END CERTIFICATE-----\n";
    let broken = "-----BEGIN CERTIFICATE-----\nAQIDBA==\n";
    for (name, text, says) in [
        ("empty.pem", "", "no certificate"),
        ("words.pem", "not a certificate\n", "no certificate"),
        ("key.pem", key.as_str(), "no certificate"),
        ("not-x509.pem", not_x509, "cannot be read"),
        ("broken.pem", broken, "broken PEM"),
    ] {
        let path = write(dir.path(), name, text);
        let refused = read_ca_file(&path).unwrap_err().to_string();
        assert!(
            refused.contains(name) && refused.contains(says),
            "{name}: {refused}"
        );
    }
    let missing = dir.path().join("missing.pem");
    let refused = read_ca_file(&missing).unwrap_err();
    assert_eq!(refused.kind(), std::io::ErrorKind::NotFound);
    assert!(refused.to_string().contains("missing.pem"), "{refused}");
}

#[test]
fn plugins_keep_verified_is_a_count_or_none_and_defaults_to_eight() {
    let dir = tempfile::tempdir().unwrap();
    let read = |text: &str| {
        let path = write(dir.path(), "ai6.cfg", text);
        Bootstrap::find(Some(&path)).map(|located| located.value.station.plugins.keep_verified())
    };
    assert_eq!(read("").unwrap(), ai6::KeepVerified::Newest(8));
    assert_eq!(
        read("[station.plugins]\nkeep_verified = 0\n").unwrap(),
        ai6::KeepVerified::Newest(0)
    );
    assert_eq!(
        read("[station.plugins]\nkeep_verified = 3\n").unwrap(),
        ai6::KeepVerified::Newest(3)
    );
    assert_eq!(
        read("[station.plugins]\nkeep_verified = \"none\"\n").unwrap(),
        ai6::KeepVerified::All
    );
    for refused in ["-1", "\"all\""] {
        assert!(
            read(&format!("[station.plugins]\nkeep_verified = {refused}\n")).is_err(),
            "{refused}"
        );
    }
}

#[test]
fn a_station_reports_a_configured_ca_file_at_info() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "chain.pem", &ca_pem());
    let url = format!("http://127.0.0.1:{}", free_port());
    let config = one_file(dir.path(), &url, free_port(), free_port());
    let text = std::fs::read_to_string(&config)
        .unwrap()
        .replace("[unex]\n", "[unex]\nca_file = \"chain.pem\"\n");
    std::fs::write(&config, text).unwrap();
    let said = starts(dir.path(), &config, &[]);
    let lines: Vec<_> = said
        .lines()
        .filter(|line| line.contains("[unex] ca_file"))
        .collect();
    assert_eq!(lines.len(), 1, "{said}");
    assert!(
        lines[0].contains(" INFO ") && lines[0].contains("[unex] ca_file is set to "),
        "{said}"
    );
    assert!(
        lines[0].contains("chain.pem") && lines[0].contains("(default none)"),
        "{said}"
    );
}

#[test]
fn a_station_with_a_bad_ca_file_does_not_start() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "empty.pem", "");
    for unex in [
        "url = \"https://unex.example\"\nca_file = \"empty.pem\"\n",
        "url = \"https://unex.example\"\nca_file = \"missing.pem\"\n\
         station_token = { provider = \"inline\", value = \"t\" }\n",
    ] {
        let path = write(dir.path(), "ai6.cfg", &format!("[unex]\n{unex}"));
        let output = ai6()
            .args(["serve", "--listen", "127.0.0.1:0", "--config"])
            .arg(&path)
            .arg("--state-dir")
            .arg(dir.path().join("state"))
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(!output.status.success(), "{said}");
        assert!(said.contains("[unex] ca_file"), "{said}");
        assert!(said.contains(".pem"), "{said}");
    }
}

#[test]
fn config_path_follows_the_flag_then_the_variable_then_the_user_directory() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let user = home.join("ai6");
    std::fs::create_dir_all(&user).unwrap();
    let in_user = write(&user, "ai6.cfg", "");
    let named = write(dir.path(), "named.cfg", "");
    let flag = write(dir.path(), "flag.cfg", "");
    let path = |flag: Option<&Path>, named: Option<&Path>| {
        let mut command = ai6();
        command
            .args(["config", "path"])
            .env("XDG_CONFIG_HOME", &home)
            .env("APPDATA", &home);
        if let Some(flag) = flag {
            command.arg("--config").arg(flag);
        }
        if let Some(named) = named {
            command.env("AI6_CONFIG", named);
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    assert_eq!(path(Some(&flag), Some(&named)), flag.display().to_string());
    assert_eq!(path(None, Some(&named)), named.display().to_string());
    assert_eq!(path(None, None), in_user.display().to_string());
}

#[test]
fn serve_help_lists_none_of_the_removed_flags() {
    let output = ai6().args(["serve", "--help"]).output().unwrap();
    assert!(output.status.success());
    let help = String::from_utf8(output.stdout).unwrap();
    for removed in [
        ["--config", "dir"].join("-").as_str(),
        "--config-poll",
        "--headquarters-lease",
        "EXPORTS_",
    ] {
        assert!(!help.contains(removed), "{removed}");
    }
    for kept in [
        "--config",
        "--provider",
        "--registry",
        "--state-dir",
        "--station",
        "--listen",
        "--plugin-path",
        "--plugin-profile",
    ] {
        assert!(help.contains(kept), "{kept}");
    }
}

/// A value a person could keep in a file, and what no message may repeat.
const PLANTED: &str = "pl4nted-s3cret-value";

/// Writes the one file every program starts from in `dir`, with the addresses it needs.
fn one_file(dir: &Path, unex_url: &str, gateway: u16, station: u16) -> PathBuf {
    std::fs::create_dir_all(dir.join("config")).unwrap();
    std::fs::write(dir.join("station-token"), "t".repeat(48)).unwrap();
    let text = include_str!("one_file.cfg")
        .replace("UNEX_URL", unex_url)
        .replace("GATEWAY_LISTEN", &format!("127.0.0.1:{gateway}"))
        .replace("STATION_LISTEN", &format!("127.0.0.1:{station}"));
    write(dir, "ai6.cfg", &text)
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[test]
fn a_station_starts_from_the_one_file_every_program_shares() {
    let dir = tempfile::tempdir().unwrap();
    let config = one_file(dir.path(), "http://127.0.0.1:9", free_port(), free_port());
    starts(dir.path(), &config, &[]);
}

/// The Station token through each built-in secret provider: a Station that cannot read it does not
/// start.
#[test]
fn a_station_starts_with_its_token_from_each_built_in_provider() {
    let token = "t".repeat(48);
    for (provider, reference, variable) in [
        (
            "file",
            r#"{ provider = "file", key = "station-token" }"#.to_owned(),
            None,
        ),
        (
            "env",
            r#"{ provider = "env", key = "AI6_TEST_STATION_TOKEN" }"#.to_owned(),
            Some(("AI6_TEST_STATION_TOKEN", token.as_str())),
        ),
        (
            "inline",
            format!(r#"{{ provider = "inline", value = "{token}" }}"#),
            None,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let config = one_file(dir.path(), "http://127.0.0.1:9", free_port(), free_port());
        let text = std::fs::read_to_string(&config).unwrap().replace(
            r#"station_token = { provider = "file", key = "station-token" }"#,
            &format!("station_token = {reference}"),
        );
        std::fs::write(&config, text).unwrap();
        let said = starts(dir.path(), &config, variable.as_slice());
        assert!(!said.contains(&token), "{provider}: {said}");
        if provider != "file" {
            assert!(
                said.contains("weaken") || said.contains("inherit") || said.contains("inline"),
                "{provider} is reported as a weakening: {said}"
            );
        }
    }
    // A token the provider cannot read stops the Station, naming where it looked.
    let dir = tempfile::tempdir().unwrap();
    let config = one_file(dir.path(), "http://127.0.0.1:9", free_port(), free_port());
    std::fs::remove_file(dir.path().join("station-token")).unwrap();
    let (code, said) = stopped(ai6().args(["serve", "--config"]).arg(&config));
    assert_eq!(code, Some(1), "{said}");
    assert!(said.contains("station-token"), "{said}");
}

/// Starts a Station from `config` in `dir` with `env` set, waits until it listens, stops it, and
/// answers what it said.
fn starts(dir: &Path, config: &Path, env: &[(&str, &str)]) -> String {
    let text = std::fs::read_to_string(config).unwrap();
    let port: u16 = text
        .lines()
        .skip_while(|line| *line != "[station]")
        .find_map(|line| line.strip_prefix("listen = \"127.0.0.1:"))
        .and_then(|rest| rest.trim_end_matches('"').parse().ok())
        .unwrap();
    let mut command = ai6();
    command.args(["serve", "--config"]).arg(config);
    for (name, value) in env {
        command.env(name, value);
    }
    // Publishing to the closed port goes on in the background and does not stop the Station.
    let mut station = command
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    let mut listening = false;
    while std::time::Instant::now() < deadline && station.try_wait().unwrap().is_none() {
        // A client given the target port as its own connects to itself; that is not the Station.
        if std::net::TcpStream::connect(("127.0.0.1", port))
            .is_ok_and(|s| s.local_addr().ok() != s.peer_addr().ok())
        {
            listening = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let _ = station.kill();
    let output = station.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(listening, "the Station listens on [station] listen: {said}");
    assert!(
        dir.join("station-state").is_dir(),
        "its state is under [station] state_dir"
    );
    assert!(
        !dir.join("unex-state").exists(),
        "the gateway's directory is not the Station's"
    );
    said
}

/// What a program that goes on serving said on standard error up to the first line holding
/// `until`; it is killed once it has said it, or at the deadline.
fn serving_until(command: &mut Command, until: &str) -> String {
    use std::io::{BufRead, BufReader};
    let mut child = command
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let stderr = child.stderr.take().unwrap();
    let (lines, heard) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if lines.send(line).is_err() {
                break;
            }
        }
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    let mut said = String::new();
    while let Ok(line) =
        heard.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
    {
        said.push_str(&line);
        said.push('\n');
        if line.contains(until) {
            break;
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    said
}

/// What a program said as it stopped: its exit code and standard error. A program that goes on
/// serving past the deadline is killed, and has no exit code to report.
///
/// A debug Station spends tens of seconds scanning its provider libraries before it reads its
/// configuration, and several times that on a machine running other builds, so the deadline is
/// `AI6_TEST_STOP_DEADLINE_SECS` seconds (default 600): it bounds a hang, never a slow start.
fn stopped(command: &mut Command) -> (Option<i32>, String) {
    let mut child = command
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let seconds = std::env::var("AI6_TEST_STOP_DEADLINE_SECS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(600);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    while child.try_wait().unwrap().is_none() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let code = child.try_wait().unwrap().and_then(|status| status.code());
    let _ = child.kill();
    let output = child.wait_with_output().unwrap();
    (code, String::from_utf8_lossy(&output.stderr).into_owned())
}

#[test]
fn a_station_starts_degraded_naming_a_key_nobody_knows_and_does_not_repeat_its_value() {
    let dir = tempfile::tempdir().unwrap();
    let config = one_file(dir.path(), "http://127.0.0.1:9", free_port(), free_port());
    let text = std::fs::read_to_string(&config).unwrap();
    for (document, key) in [
        (
            format!("nobody_knows = \"{PLANTED}\"\n{text}"),
            "nobody_knows",
        ),
        (
            text.replace(
                "[unex.access]",
                &format!("[unex.access]\nnobody = \"{PLANTED}\""),
            ),
            "unex.access.nobody",
        ),
        (
            text.replace("[station]", &format!("[station]\nlisten2 = \"{PLANTED}\"")),
            "station.listen2",
        ),
    ] {
        std::fs::write(&config, document).unwrap();
        let said = serving_until(
            ai6().args(["serve", "--config"]).arg(&config),
            "starting degraded",
        );
        assert!(said.contains("starting degraded"), "{said}");
        assert!(said.contains(key), "names {key}: {said}");
        assert!(said.contains("ai6.cfg"), "names the file: {said}");
        assert!(!said.contains(PLANTED), "{said}");
    }
}

/// `[oo]` is the app's: no Rust program asks what is in it.
#[test]
fn every_program_leaves_oo_unread() {
    let read = read("[oo]\nanything = { at = \"all\" }\nnumber = 1\n").unwrap();
    assert_eq!(read.oo["number"], 1);
}

#[test]
fn a_secret_in_a_refused_document_appears_in_no_message_in_any_format() {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in [
        (
            "toml.cfg",
            format!(
                "[provider]\npassword = {{ provider = \"inline\", value = \"{PLANTED}\" }}\nunknown = 1\n"
            ),
        ),
        (
            "json.json",
            format!(
                r#"{{"provider": {{"password": {{"provider": "inline", "value": "{PLANTED}"}}, "unknown": 1}}}}"#
            ),
        ),
        (
            "yaml.yaml",
            format!(
                "provider:\n  password:\n    provider: inline\n    value: {PLANTED}\n  unknown: 1\n"
            ),
        ),
        ("toml2.cfg", format!("[unex]\nlisten = \"{PLANTED}\"\n")),
        (
            "json2.cfg",
            format!("#!json\n{{\"unex\": {{\"listen\": \"{PLANTED}\"}}}}\n"),
        ),
        ("yaml2.cfg", format!("#!yaml\nunex:\n  listen: {PLANTED}\n")),
        ("broken.cfg", format!("[unex]\nurl = \"{PLANTED}\n")),
        (
            "brokenjson.cfg",
            format!("#!json\n{{\"url\": \"{PLANTED}\n"),
        ),
        ("brokenyaml.yaml", format!("url: \"{PLANTED}\n")),
    ] {
        let path = write(dir.path(), name, &text);
        let refused = Bootstrap::read(&path).unwrap_err();
        let shown = format!("{refused} {refused:?}");
        assert!(!shown.contains(PLANTED), "{name}: {shown}");
        let output = ai6()
            .args(["identity", "--config"])
            .arg(&path)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{name}: {said}");
        assert!(!said.contains(PLANTED), "{name}: {said}");
    }
}

#[test]
fn a_key_outside_its_section_is_refused_by_name() {
    for (text, key) in [
        ("station = \"hq-1\"\n", "station"),
        ("state_dir = \"state\"\n", "state_dir"),
        ("[plugins]\npaths = []\n", "plugins"),
        ("[identity]\ndir = \"x\"\n", "identity"),
        ("[secrets]\ndir = \"x\"\n", "secrets"),
        ("[unex]\nurl = \"https://u\"\ntoken = \"t\"\n", "unex.token"),
    ] {
        let refused = read(text).map(|_| ()).unwrap_err();
        assert!(refused.contains(key), "{text}: {refused}");
    }
}

#[test]
fn the_token_is_one_key_for_both_sides_of_the_station_channel() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "station-token", "t");
    let path = write(
        dir.path(),
        "ai6.cfg",
        "[unex]\nurl = \"https://unex.example\"\nstation_token = { provider = \"file\", key = \"station-token\" }\n",
    );
    let located = Bootstrap::find(Some(&path)).unwrap();
    assert_eq!(
        located.value.unex.station_token,
        Some(SecretRef::file(
            dir.path().join("station-token").to_string_lossy()
        )),
        "relative to the file, whichever program reads it"
    );
}

#[test]
fn config_schema_lists_the_sections_and_prints_one_as_its_declaration_states_it() {
    let listed = ai6().args(["config", "schema"]).output().unwrap();
    assert!(listed.status.success());
    let listed = String::from_utf8(listed.stdout).unwrap();
    for line in [
        "provider\tConfiguration provider",
        "record.station.scheduler\tThe scheduler",
        "record.unex.gateway\tThe gateway",
        "oo.chat\tMoneypenny's chat",
    ] {
        assert!(listed.contains(line), "{line}\n{listed}");
    }

    let one = ai6()
        .args(["config", "schema", "record.station.scheduler"])
        .output()
        .unwrap();
    assert!(one.status.success());
    let schema: serde_json::Value = serde_json::from_slice(&one.stdout).unwrap();
    let check_in = &schema["properties"]["check_in"];
    assert_eq!(check_in["title"], "Between check-ins with the Registry");
    assert_eq!(check_in["default"], 15.0);
    assert_eq!(check_in["format"], "seconds");

    let none = ai6()
        .args(["config", "schema", "no.such.section"])
        .output()
        .unwrap();
    assert!(!none.status.success());
    let said = String::from_utf8(none.stderr).unwrap();
    assert!(said.contains("no.such.section"), "{said}");
}

#[test]
fn config_public_holds_only_the_allow_list_and_names_what_it_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let config = write(
        dir.path(),
        "ai6.cfg",
        &format!(
            "[provider]\npassword = {{ provider = \"inline\", value = \"{PLANTED}\" }}\n[unex]\nurl = \"https://ai6.example\"\n\
             station_token = {{ provider = \"inline\", value = \"{PLANTED}\" }}\nca_file = \"{PLANTED}.pem\"\n\
             [station]\nid = \"{PLANTED}\"\n[oo.appearance]\ntheme = \"dusk\"\n\
             [oo.chat]\nwidth = 480\nnote = \"{PLANTED}\"\n[oo.agents]\norigins = [\"wss://agents.example\"]\n"
        ),
    );
    let output = ai6()
        .args(["config", "public", "--config"])
        .arg(&config)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let printed = String::from_utf8(output.stdout).unwrap();
    let said = String::from_utf8(output.stderr).unwrap();
    assert!(!printed.contains(PLANTED), "{printed}");
    assert!(!said.contains(PLANTED), "{said}");
    assert!(said.contains("oo.chat.note"), "{said}");
    let read = read(&printed).unwrap();
    assert_eq!(read.unex.url.as_deref(), Some("https://ai6.example"));
    assert_eq!(read.oo["appearance"]["theme"], "dusk");
    assert_eq!(read.oo["chat"]["width"], 480);
    assert_eq!(read.oo["agents"]["origins"][0], "wss://agents.example");

    let public = dir.path().join("web-ai6.cfg");
    let output = ai6()
        .args(["config", "public", "--config"])
        .arg(&config)
        .arg("--output")
        .arg(&public)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(std::fs::read_to_string(&public).unwrap(), printed);

    // A file a person named as the output must not lose what the file does not make public.
    let before = std::fs::read_to_string(&config).unwrap();
    let output = ai6()
        .args(["config", "public", "--config"])
        .arg(&config)
        .arg("--output")
        .arg(&config)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), before);
    assert!(String::from_utf8_lossy(&output.stderr).contains("own file"));

    // A refused file writes nothing, and a key nobody knows refuses it as every program does.
    std::fs::write(&config, format!("nobody = \"{PLANTED}\"\n")).unwrap();
    let output = ai6()
        .args(["config", "public", "--config"])
        .arg(&config)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{said}");
    assert!(said.contains("nobody") && !said.contains(PLANTED), "{said}");
    assert!(output.stdout.is_empty());
}

#[test]
fn the_start_retry_settings_default_to_a_growing_wait_with_no_end() {
    use std::time::Duration;
    let retry = read("").unwrap().provider.start_retry().unwrap();
    let mut waits = Vec::new();
    let mut last = None;
    let mut waited = Duration::ZERO;
    for _ in 0..9 {
        let wait = retry.next_wait(last, waited).expect("never gives up");
        waits.push(wait.as_secs());
        last = Some(wait);
        waited += wait;
    }
    assert_eq!(waits, [1, 2, 4, 8, 16, 32, 60, 60, 60]);
}

#[test]
fn the_start_retry_settings_have_no_floor_and_a_time_to_give_up() {
    use std::time::Duration;
    let read = read(
        "[provider]\nretry_first = 0\nretry_factor = 1.5\nretry_longest = 10\nretry_for = 3\n",
    )
    .unwrap();
    let retry = read.provider.start_retry().unwrap();
    assert_eq!(retry.next_wait(None, Duration::ZERO), Some(Duration::ZERO));
    // The last wait stops at the limit, then there is none.
    let wait = retry
        .next_wait(Some(Duration::from_secs(4)), Duration::from_secs(2))
        .unwrap();
    assert_eq!(wait, Duration::from_secs(1));
    assert_eq!(
        retry.next_wait(Some(wait), Duration::from_secs(3)),
        None,
        "spent"
    );
    let now = read_provider("retry_for = 0");
    assert_eq!(now.next_wait(None, Duration::ZERO), None);
}

fn read_provider(lines: &str) -> ai6::bootstrap::StartRetry {
    read(&format!("[provider]\n{lines}\n"))
        .unwrap()
        .provider
        .start_retry()
        .unwrap()
}

#[test]
fn a_retry_factor_that_is_not_a_number_is_refused() {
    let read = read("[provider]\nretry_factor = -1\n").unwrap();
    let said = read.provider.start_retry().unwrap_err();
    assert!(said.contains("retry_factor"), "{said}");
}

/// Runs `ai6 serve` on a Registry at `location`, with `provider` lines, to its end.
fn serve_with_registry(
    location: &str,
    provider: &str,
) -> (Option<i32>, String, std::time::Duration) {
    let dir = tempfile::tempdir().unwrap();
    let config = write(
        dir.path(),
        "ai6.cfg",
        &format!("[provider]\n{provider}\n[registry]\nlocation = \"{location}\"\n"),
    );
    let started = std::time::Instant::now();
    let (code, said) = stopped(
        ai6()
            .args(["serve", "--listen", "127.0.0.1:0", "--config"])
            .arg(&config)
            .arg("--state-dir")
            .arg(dir.path().join("state")),
    );
    (code, said, started.elapsed())
}

#[test]
fn a_station_whose_registry_refuses_connections_says_so_and_tries_again_until_its_time_is_up() {
    let port = free_port();
    let (code, said, _) = serve_with_registry(
        &format!("postgres://u@127.0.0.1:{port}/db?sslmode=disable"),
        "retry_first = 0.05\nretry_longest = 0.1\nretry_for = 1",
    );
    assert_eq!(code, Some(1), "{said}");
    assert!(
        said.contains("attempt 2 to open the Registry failed"),
        "{said}"
    );
    assert!(said.contains("trying again in"), "{said}");
    assert!(said.contains("the Registry at"), "{said}");
    assert!(said.contains("cannot be opened"), "{said}");
}

#[test]
fn a_station_that_may_not_retry_exits_at_the_first_refusal() {
    let port = free_port();
    let (code, said, _) = serve_with_registry(
        &format!("postgres://u@127.0.0.1:{port}/db?sslmode=disable"),
        "retry_for = 0",
    );
    assert_eq!(code, Some(1), "{said}");
    assert!(!said.contains("trying again"), "{said}");
    assert!(said.contains("cannot be opened"), "{said}");
}

#[test]
fn a_registry_location_retrying_cannot_fix_exits_at_once_with_its_reason() {
    // Retry for ever: the exit proves the refusal was not retried.
    let (code, said, took) =
        serve_with_registry("postgres://u@127.0.0.1:notaport/db", "retry_first = 3600");
    assert_eq!(code, Some(1), "{said}");
    assert!(!said.contains("trying again"), "{said}");
    assert!(said.contains("the Registry at"), "{said}");
    assert!(said.contains("cannot be opened"), "{said}");
    assert!(took.as_secs() < 100, "{took:?}");
}

/// A private key another release or a restored backup left open to other users is closed when the
/// Station starts, once, and the Station says which files it closed.
#[cfg(unix)]
#[test]
fn a_station_closes_its_private_files_that_are_open_to_other_users_and_says_which() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    let config = one_file(dir.path(), "http://127.0.0.1:9", free_port(), free_port());
    let identity_dir = dir.path().join("station-identity");
    std::fs::create_dir_all(&identity_dir).unwrap();
    let identity = ai6::station::identity::Identity::generate().unwrap();
    let identity_file = identity_dir.join("identity.pem");
    std::fs::write(&identity_file, identity.to_pem().unwrap()).unwrap();
    let sealing_file = identity_dir.join("sealing.key");
    ai6::directorates::q::sealing::SealingKey::open_or_create(&sealing_file).unwrap();
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    for file in [&identity_file, &sealing_file] {
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o644)).unwrap();
    }

    let said = starts(dir.path(), &config, &[]);

    for file in [&identity_file, &sealing_file] {
        assert_eq!(mode(file), 0o600, "{}", file.display());
    }
    let lines: Vec<_> = said
        .lines()
        .filter(|line| line.contains("private files readable by their owner alone"))
        .collect();
    assert_eq!(lines.len(), 1, "{said}");
    assert!(lines[0].starts_with("ai6: info: "), "{said}");
    assert!(lines[0].contains("identity.pem"), "{said}");
    assert!(lines[0].contains("sealing.key"), "{said}");
    assert_eq!(
        ai6::station::identity::Identity::read(&identity_file)
            .unwrap()
            .unwrap()
            .fingerprint(),
        identity.fingerprint()
    );
}
