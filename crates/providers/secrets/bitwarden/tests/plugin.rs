//! Loads the built library through the Station's plugin host, so the settings cross the real
//! Guatiao boundary, and runs it against a stand-in `bw` program.

use ai6::station::plugins::Plugins;

fn plugins() -> Plugins {
    let deps = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .to_owned();
    Plugins::scan(&[deps])
}

fn config(settings: &str) -> ai6::guatiao::Value {
    let table: toml::Table = toml::from_str(settings).unwrap();
    ai6::provider_settings::table_value(&table).unwrap()
}

#[test]
fn the_library_loads_and_marks_its_credentials_sensitive_so_a_station_reads_them_as_references() {
    let plugins = plugins();
    assert!(
        plugins
            .secret_providers()
            .iter()
            .any(|provider| provider.id == "bitwarden"),
        "{:?}",
        plugins.scan_summary()
    );
    let schema =
        ai6::guatiao::schema::read::SchemaRef::new(plugins.config_schema("bitwarden").unwrap())
            .unwrap();
    for name in ["session", "password", "client_secret"] {
        let field = schema.find(name).unwrap_or_else(|| panic!("{name}"));
        assert!(field.is_sensitive(), "{name}");
    }
    for name in [
        "program",
        "server",
        "allow_http",
        "data_dir",
        "client_id",
        "timeout_secs",
    ] {
        let field = schema.find(name).unwrap_or_else(|| panic!("{name}"));
        assert!(!field.is_sensitive(), "{name}");
    }
    let closed: &ai6::guatiao::Map = schema.as_value().try_into().unwrap();
    let closed = closed.get("additionalProperties").unwrap();
    assert_eq!(bool::try_from(closed), Ok(false));
}

#[test]
fn a_setting_it_does_not_have_is_refused_and_the_message_does_not_quote_it() {
    let plugins = plugins();
    let refused = plugins.secret_provider(
        "bitwarden",
        Some(&config(
            "session = \"planted-0451\"\nvault = \"planted-0451\"",
        )),
    );
    let error = refused.err().expect("an unknown setting is refused");
    assert!(!format!("{error:?} {error}").contains("planted-0451"));
    let neither = plugins.secret_provider("bitwarden", Some(&config("timeout_secs = 5")));
    assert!(neither.is_err());
}

#[cfg(unix)]
mod unix {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use ai6::SecretFields;
    use ai6::directorates::q::SecretKeeper;

    use super::*;

    const SESSION: &str = "planted-session-0451";

    /// A `bw` that logs its arguments, and answers `get item` for one session key.
    fn fake_bw(dir: &Path) -> String {
        std::fs::write(
            dir.join("item.json"),
            r#"{"name":"forge","login":{"username":"bot","password":"planted-password-0451"}}"#,
        )
        .unwrap();
        let path = dir.join("bw");
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\n\
                 here=$(dirname \"$0\")\n\
                 echo \"$@\" >> \"$here/argv.log\"\n\
                 case \"$1\" in\n\
                 get)\n\
                   [ \"$3\" = hang ] && exec sleep 30\n\
                   if [ \"$BW_SESSION\" = {SESSION} ]; then cat \"$here/item.json\"; exit 0; fi\n\
                   echo 'Vault is locked.' >&2; exit 1;;\n\
                 esac\n\
                 exit 2\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path.display().to_string()
    }

    fn keeper(tool: &str, session: &str, extra: &str) -> SecretKeeper {
        let built = plugins()
            .secret_provider(
                "bitwarden",
                Some(&config(&format!(
                    "program = {tool:?}\nsession = {session:?}\n{extra}"
                ))),
            )
            .unwrap();
        SecretKeeper::new(built).unwrap()
    }

    #[test]
    fn the_session_reaches_the_program_in_its_environment_and_in_no_argument() {
        let dir = tempfile::tempdir().unwrap();
        let tool = fake_bw(dir.path());
        let keeper = keeper(&tool, SESSION, "");
        let read = keeper.read("forge", &SecretFields::default()).unwrap();
        assert_eq!(read.value.expose(), "planted-password-0451");

        let argv = std::fs::read_to_string(dir.path().join("argv.log")).unwrap();
        assert!(argv.contains("get item forge"), "{argv}");
        assert!(
            !argv.contains(SESSION) && !argv.contains("planted-password"),
            "{argv}"
        );

        let locked = super::unix::keeper(&tool, "another-session", "")
            .read("forge", &SecretFields::default())
            .err()
            .unwrap();
        assert!(!format!("{locked:?}").contains("another-session"));
    }

    #[test]
    fn a_program_that_does_not_answer_is_stopped_at_the_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let tool = fake_bw(dir.path());
        let keeper = keeper(&tool, SESSION, "timeout_secs = 1");
        let began = std::time::Instant::now();
        assert!(keeper.read("hang", &SecretFields::default()).is_err());
        assert!(began.elapsed() < std::time::Duration::from_secs(20));
    }

    #[test]
    fn a_missing_program_says_so() {
        let keeper = keeper("/nonexistent/bw", SESSION, "");
        let failed = keeper.read("k", &SecretFields::default()).err().unwrap();
        assert!(failed.message.to_string().contains("could not be started"));
    }
}
