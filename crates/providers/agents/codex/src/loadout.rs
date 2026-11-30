//! A Mission thread's loadout on Codex: its MCP servers as `mcp_servers.<name>` overrides of the
//! app server (a server's `deny` list as `disabled_tools`), and its sandbox profile as a Codex
//! permission profile: the whole filesystem readable, only the profile's `read_write` paths
//! writable, its `read_only` paths not, and no network.
//!
//! Codex's profile has no host list: with its network on, app-server threads started no proxy
//! (Codex 0.164.0, see [`crate::sandbox`]), so a profile that names hosts is one this handler
//! cannot hold, and the part it can give instead is no network at all.

use std::collections::BTreeMap;

use ai6::directorates::section_00::loadout::{LoadoutSupport, RunLoadout};
use ai6::guatiao::Status;
use ai6::guatiao::library::ProviderError;
use serde_json::Value;

use crate::sandbox::{table, windows_sandbox};
use crate::{CodexConfig, internal, is_remote_hands, refuse, sandbox};

/// The permission profile a Mission thread's loadout runs under.
pub(crate) const PROFILE: &str = "ai6_loadout";

const NO_HOSTS: &str = "Codex's sandbox profile keeps no host list (an app-server thread started \
                        no proxy with the profile's network on), so the thread gets no network \
                        at all instead";

/// What this handler applies of a loadout where Codex's sandbox is `unavailable` for the reason
/// given, or runs when that is `None`.
pub(crate) fn support(unavailable: Option<String>) -> LoadoutSupport {
    LoadoutSupport {
        mcp: None,
        mcp_deny: None,
        sandbox_write: unavailable.clone(),
        sandbox_no_network: unavailable,
        sandbox_hosts: Some(NO_HOSTS.to_owned()),
    }
}

/// What a loadout adds to a thread.
#[derive(Debug, Clone, Default)]
pub(crate) struct Applied {
    /// `-c` overrides of the app server, after `app-server`.
    pub(crate) overrides: Vec<String>,
    /// The permission profile the thread must run under, when the loadout has a sandbox.
    pub(crate) profile: Option<Profile>,
}

/// The permission profile of a loadout's sandbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Profile {
    rules: Vec<(String, &'static str)>,
}

fn valid_server_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

/// A TOML basic string (a JSON string is one).
fn text(value: &str) -> Result<String, ProviderError> {
    serde_json::to_string(value).map_err(internal)
}

/// Applies `loadout` to a thread started in `cwd` with `environment`. `restricted` is an
/// answer-only, assistant or `desk` thread, which takes no loadout.
///
/// # Errors
///
/// A part this handler cannot apply that the loadout does not accept as unenforced.
pub(crate) fn apply(
    config: &CodexConfig,
    loadout: &RunLoadout,
    environment: &BTreeMap<String, String>,
    cwd: &str,
    restricted: bool,
) -> Result<Applied, ProviderError> {
    let unavailable = if loadout.sandbox.is_some() && !restricted {
        sandbox::unavailable(config, environment)
    } else {
        None
    };
    apply_with(
        loadout,
        &support(unavailable),
        is_remote_hands(environment),
        cwd,
        restricted,
    )
}

pub(crate) fn apply_with(
    loadout: &RunLoadout,
    support: &LoadoutSupport,
    remote_hands: bool,
    cwd: &str,
    restricted: bool,
) -> Result<Applied, ProviderError> {
    if loadout.is_empty() {
        return Ok(Applied::default());
    }
    if restricted {
        return Err(refuse(
            Status::GUATIAO_ERR_UNSUPPORTED,
            "a thread that reads and answers, or works at desk, takes no loadout: its MCP servers \
             and sandbox profile are applied at field clearance",
        ));
    }
    let weakened = loadout
        .check(support, remote_hands)
        .map_err(|reason| refuse(Status::GUATIAO_ERR_UNSUPPORTED, reason))?;
    for line in weakened {
        eprintln!("ai6: warning: Codex loadout: {line}");
    }
    let mut overrides = Vec::new();
    for server in &loadout.mcp_servers {
        if !valid_server_name(&server.name) {
            return Err(refuse(
                Status::GUATIAO_ERR_BAD_VALUE,
                format!(
                    "MCP server {:?} cannot be handed to Codex: a name is up to 64 letters, \
                     digits, '_' and '-'",
                    server.name
                ),
            ));
        }
        let command = server.command_in(cwd);
        let args = command[1..]
            .iter()
            .map(|arg| text(arg))
            .collect::<Result<Vec<_>, _>>()?;
        let key = format!("mcp_servers.{}", server.name);
        // Codex asks about each MCP call otherwise, which fails it under approval `never`.
        for (name, value) in [
            ("command", text(&command[0])?),
            ("args", format!("[{}]", args.join(","))),
            ("default_tools_approval_mode", "\"approve\"".to_owned()),
        ] {
            overrides.extend(["-c".to_owned(), format!("{key}.{name}={value}")]);
        }
        if !server.deny.is_empty() {
            let denied = server
                .deny
                .iter()
                .map(|tool| text(tool))
                .collect::<Result<Vec<_>, _>>()?;
            overrides.extend([
                "-c".to_owned(),
                format!("{key}.disabled_tools=[{}]", denied.join(",")),
            ]);
        }
    }
    let mut profile = None;
    if let Some(sandbox) = &loadout.sandbox
        && support.sandbox_write.is_none()
    {
        let resolved = sandbox
            .resolve(cwd)
            .map_err(|reason| refuse(Status::GUATIAO_ERR_BAD_VALUE, reason))?;
        let mut rules = vec![(":root".to_owned(), "read")];
        rules.extend(resolved.read_write.into_iter().map(|path| (path, "write")));
        rules.extend(resolved.read_only.into_iter().map(|path| (path, "read")));
        // A key given twice makes the inline table invalid TOML; the later rule is the narrower.
        let mut seen = std::collections::HashSet::new();
        let mut kept: Vec<(String, &'static str)> = Vec::new();
        for (path, access) in rules.into_iter().rev() {
            if seen.insert(path.clone()) {
                kept.push((path, access));
            }
        }
        kept.reverse();
        let profile_rules = Profile { rules: kept };
        overrides.extend(profile_rules.overrides());
        profile = Some(profile_rules);
    }
    Ok(Applied { overrides, profile })
}

impl Profile {
    /// The `-c` overrides that run the thread's commands in this profile, chosen as the default;
    /// on Windows with the MXC sandbox, the one implementation that restricts writes by path.
    fn overrides(&self) -> Vec<String> {
        let mut argv = windows_sandbox();
        argv.extend([
            "-c".to_owned(),
            format!(
                "permissions.{PROFILE}={{filesystem={}}}",
                table(&self.rules)
            ),
            "-c".to_owned(),
            format!("default_permissions=\"{PROFILE}\""),
        ]);
        argv
    }

    /// The profile's filesystem rules.
    #[cfg(test)]
    pub(crate) fn rules(&self) -> &[(String, &'static str)] {
        &self.rules
    }

    /// Checks an app server's effective configuration (the result of `config/read`): this
    /// profile is the default, holds exactly these filesystem rules and gives no network. Codex
    /// merges a user's `[permissions.<name>]` table into the one passed with `-c`.
    pub(crate) fn check_config(&self, result: &Value) -> Result<(), String> {
        let config = result.get("config").unwrap_or(&Value::Null);
        let mut found = Vec::new();
        match config.get("default_permissions") {
            Some(Value::String(name)) if name == PROFILE => {}
            other => found.push(format!("default_permissions is {}", shown(other))),
        }
        match config
            .pointer(&format!("/permissions/{PROFILE}"))
            .and_then(Value::as_object)
        {
            None => found.push(format!("permissions.{PROFILE} is missing")),
            Some(profile) => {
                for (key, value) in profile {
                    if key == "filesystem" {
                        found.extend(self.filesystem_changes(value));
                    } else if !value.is_null() {
                        found.push(format!("permissions.{PROFILE}.{key} is {value}"));
                    }
                }
            }
        }
        changed(found)
    }

    fn filesystem_changes(&self, table: &Value) -> Vec<String> {
        let Some(table) = table.as_object() else {
            return vec![format!("permissions.{PROFILE}.filesystem is {table}")];
        };
        let expected: BTreeMap<&str, &str> = self
            .rules
            .iter()
            .map(|(key, access)| (key.as_str(), *access))
            .collect();
        let mut found: Vec<String> = table
            .iter()
            .filter(|(key, value)| {
                !value.is_null() && value.as_str() != expected.get(key.as_str()).copied()
            })
            .map(|(key, value)| format!("permissions.{PROFILE}.filesystem has {key:?} = {value}"))
            .collect();
        found.extend(
            expected
                .keys()
                .filter(|key| table.get(**key).is_none_or(Value::is_null))
                .map(|key| format!("permissions.{PROFILE}.filesystem lacks {key:?}")),
        );
        found
    }

    /// Checks the thread `thread/start` or `thread/resume` answered with: it runs in this profile
    /// and its sandbox has no network.
    pub(crate) fn check_thread(&self, result: &Value) -> Result<(), String> {
        let mut found = Vec::new();
        match result.pointer("/activePermissionProfile/id") {
            Some(Value::String(name)) if name == PROFILE => {}
            other => found.push(format!(
                "the thread's permission profile is {}",
                shown(other)
            )),
        }
        if result.pointer("/sandbox/networkAccess") == Some(&Value::Bool(true)) {
            found.push("the thread's sandbox has network access".to_owned());
        }
        changed(found)
    }
}

fn shown(value: Option<&Value>) -> String {
    value.map_or_else(|| "missing".to_owned(), Value::to_string)
}

fn changed(found: Vec<String>) -> Result<(), String> {
    if found.is_empty() {
        return Ok(());
    }
    Err(format!(
        "Codex's configuration changes the sandbox profile the loadout runs the thread in ({}): \
         remove that from Codex's config.toml or its managed configuration",
        found.join("; ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai6::directorates::section_00::loadout::{
        ACCEPT_SANDBOX_NETWORK, LoadoutMcp, LoadoutSandbox,
    };
    use serde_json::json;

    fn files(deny: &[&str]) -> LoadoutMcp {
        LoadoutMcp {
            name: "files".to_owned(),
            command: vec!["mcp-files".to_owned(), "$WORKTREE/docs".to_owned()],
            deny: deny.iter().map(|tool| (*tool).to_owned()).collect(),
        }
    }

    fn sandbox_of(read_write: &[&str], read_only: &[&str], network: &[&str]) -> LoadoutSandbox {
        let own = |list: &[&str]| list.iter().map(|path| (*path).to_owned()).collect();
        LoadoutSandbox {
            name: "tight".to_owned(),
            read_write: own(read_write),
            read_only: own(read_only),
            network: own(network),
        }
    }

    fn go(loadout: &RunLoadout) -> Result<Applied, ProviderError> {
        apply_with(loadout, &support(None), false, "/work", false)
    }

    #[test]
    fn a_server_is_started_with_its_tools_approved_and_its_denied_tools_disabled() {
        let loadout = RunLoadout {
            mcp_servers: vec![files(&["delete", "rm"])],
            ..RunLoadout::default()
        };
        let applied = go(&loadout).unwrap();
        assert_eq!(
            applied.overrides,
            [
                "-c",
                "mcp_servers.files.command=\"mcp-files\"",
                "-c",
                "mcp_servers.files.args=[\"/work/docs\"]",
                "-c",
                "mcp_servers.files.default_tools_approval_mode=\"approve\"",
                "-c",
                "mcp_servers.files.disabled_tools=[\"delete\",\"rm\"]",
            ]
        );
        assert!(applied.profile.is_none());
    }

    #[test]
    fn a_profile_is_a_permission_profile_that_writes_only_its_paths() {
        let loadout = RunLoadout {
            sandbox: Some(sandbox_of(
                &["$WORKTREE", "/var/scratch"],
                &["$WORKTREE/.git"],
                &[],
            )),
            ..RunLoadout::default()
        };
        let applied = go(&loadout).unwrap();
        let profile = applied.profile.unwrap();
        assert_eq!(
            profile.rules(),
            [
                (":root".to_owned(), "read"),
                ("/work".to_owned(), "write"),
                ("/var/scratch".to_owned(), "write"),
                ("/work/.git".to_owned(), "read"),
            ]
        );
        let text = applied.overrides.join(" ");
        assert!(
            text.contains("permissions.ai6_loadout={filesystem={"),
            "{text}"
        );
        assert!(
            text.contains("default_permissions=\"ai6_loadout\""),
            "{text}"
        );
        assert!(!text.contains("network"), "no network table: {text}");
    }

    #[test]
    fn a_profile_with_hosts_is_refused_unless_accepted_and_then_gets_no_network() {
        let loadout = RunLoadout {
            sandbox: Some(sandbox_of(&["$WORKTREE"], &[], &["example.org"])),
            ..RunLoadout::default()
        };
        let refused = go(&loadout).unwrap_err();
        assert!(refused.to_string().contains("no host list"), "{refused}");
        assert!(
            refused.to_string().contains(ACCEPT_SANDBOX_NETWORK),
            "{refused}"
        );
        let accepted = RunLoadout {
            accepted: vec![ACCEPT_SANDBOX_NETWORK.to_owned()],
            ..loadout
        };
        let applied = go(&accepted).unwrap();
        assert!(applied.profile.is_some());
    }

    #[test]
    fn without_a_sandbox_the_profile_is_refused_not_dropped() {
        let loadout = RunLoadout {
            sandbox: Some(sandbox_of(&["$WORKTREE"], &[], &[])),
            ..RunLoadout::default()
        };
        let support = support(Some(
            "Codex's sandbox did not run a command here".to_owned(),
        ));
        let refused = apply_with(&loadout, &support, false, "/work", false).unwrap_err();
        assert!(
            refused.to_string().contains("did not run a command"),
            "{refused}"
        );
    }

    #[test]
    fn a_restricted_thread_and_a_theater_run_take_no_loadout() {
        let loadout = RunLoadout {
            mcp_servers: vec![files(&[])],
            ..RunLoadout::default()
        };
        assert!(apply_with(&loadout, &support(None), false, "/work", true).is_err());
        assert!(apply_with(&loadout, &support(None), true, "/work", false).is_err());
    }

    #[test]
    fn a_thread_whose_environment_serves_a_theaters_tools_is_taken_for_remote_hands() {
        let loadout = RunLoadout {
            mcp_servers: vec![files(&[])],
            ..RunLoadout::default()
        };
        let theater = BTreeMap::from([
            (
                "AI6_THEATER_MCP_URL".to_owned(),
                "http://theater.invalid/mcp".to_owned(),
            ),
            ("AI6_THEATER_MCP_TOKEN".to_owned(), "token".to_owned()),
        ]);
        let config = CodexConfig::default();
        assert!(
            apply(&config, &loadout, &theater, "/work", false).is_err(),
            "a Theater's thread must refuse a server the Station would start"
        );
        assert!(apply(&config, &loadout, &BTreeMap::new(), "/work", false).is_ok());
    }

    #[test]
    fn the_effective_configuration_is_checked_against_the_profile() {
        let profile = Profile {
            rules: vec![(":root".to_owned(), "read"), ("/work".to_owned(), "write")],
        };
        let good = json!({"config": {
            "default_permissions": PROFILE,
            "permissions": {PROFILE: {"filesystem": {":root": "read", "/work": "write"}}}
        }});
        assert_eq!(profile.check_config(&good), Ok(()));
        let merged = json!({"config": {
            "default_permissions": PROFILE,
            "permissions": {PROFILE: {
                "filesystem": {":root": "read", "/work": "write", "/": "write"},
                "network": {"enabled": true}
            }}
        }});
        let refused = profile.check_config(&merged).unwrap_err();
        assert!(
            refused.contains("\"/\" = \"write\"") && refused.contains("network"),
            "{refused}"
        );
        let thread = json!({"activePermissionProfile": {"id": PROFILE}, "sandbox": {"networkAccess": false}});
        assert_eq!(profile.check_thread(&thread), Ok(()));
        let open =
            json!({"activePermissionProfile": {"id": "other"}, "sandbox": {"networkAccess": true}});
        let refused = profile.check_thread(&open).unwrap_err();
        assert!(
            refused.contains("other") && refused.contains("network access"),
            "{refused}"
        );
    }
}
