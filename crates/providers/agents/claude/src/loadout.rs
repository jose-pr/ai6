//! A Mission Run's loadout on Claude Code: its MCP servers as `--mcp-config` entries and a
//! server's `deny` list as `--disallowedTools` rules.

use std::collections::BTreeMap;

use ai6::directorates::section_00::loadout::{LoadoutSupport, RunLoadout};
use ai6::guatiao::Status;
use ai6::guatiao::library::ProviderError;
use serde_json::{Map, json};

use super::refuse;

const NO_SANDBOX: &str = "this handler applies no sandbox profile to Claude Code";

/// What this handler applies of a loadout: the servers and their deny lists, no sandbox profile.
pub(crate) fn support() -> LoadoutSupport {
    LoadoutSupport {
        mcp: None,
        mcp_deny: None,
        sandbox_write: Some(NO_SANDBOX.to_owned()),
        sandbox_no_network: Some(NO_SANDBOX.to_owned()),
        sandbox_hosts: Some(NO_SANDBOX.to_owned()),
    }
}

fn valid_server_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

/// Adds `items` to the list the flag `flag` takes (variadic, comma-joined), or the flag.
fn append(argv: &mut Vec<String>, flag: &str, items: &[String]) {
    if items.is_empty() {
        return;
    }
    let joined = items.join(",");
    match argv.iter().position(|arg| arg == flag) {
        Some(at) if at + 1 < argv.len() => {
            let list = &mut argv[at + 1];
            if !list.is_empty() {
                list.push(',');
            }
            list.push_str(&joined);
        }
        _ => argv.extend([flag.to_owned(), joined]),
    }
}

/// Applies `loadout` to a field Run's launch flags. `restricted` is a Run that reads and answers
/// (answer-only, assistant, or held to reading), which takes no loadout.
///
/// # Errors
///
/// A part this handler cannot apply that the loadout does not accept as unenforced, in a
/// sentence.
pub(crate) fn apply(
    argv: &mut Vec<String>,
    loadout: &RunLoadout,
    environment: &BTreeMap<String, String>,
    working_directory: &str,
    restricted: bool,
) -> Result<(), ProviderError> {
    let remote_hands = super::has_endpoint(environment, "AI6_THEATER_MCP");
    apply_with(
        argv,
        loadout,
        &support(),
        remote_hands,
        working_directory,
        restricted,
    )
}

/// [`apply`] for a handler that declares `support`.
fn apply_with(
    argv: &mut Vec<String>,
    loadout: &RunLoadout,
    support: &LoadoutSupport,
    remote_hands: bool,
    working_directory: &str,
    restricted: bool,
) -> Result<(), ProviderError> {
    if loadout.is_empty() {
        return Ok(());
    }
    if restricted {
        return Err(refuse(
            Status::GUATIAO_ERR_UNSUPPORTED,
            "a Run held to reading takes no loadout: its MCP servers and sandbox profile are \
             applied from the Run's field stage",
        ));
    }
    let weakened = loadout
        .check(support, remote_hands)
        .map_err(|reason| refuse(Status::GUATIAO_ERR_UNSUPPORTED, reason))?;
    for line in weakened {
        eprintln!("ai6: weakening: {line}");
    }
    let mut servers = Map::new();
    let (mut allow, mut deny) = (Vec::new(), Vec::new());
    for server in &loadout.mcp_servers {
        if !valid_server_name(&server.name) {
            return Err(refuse(
                Status::GUATIAO_ERR_BAD_VALUE,
                format!(
                    "MCP server {:?} cannot be handed to Claude Code: a name is up to 64 letters, \
                     digits, '_' and '-'",
                    server.name
                ),
            ));
        }
        let command = server.command_in(working_directory);
        servers.insert(
            server.name.clone(),
            json!({ "type": "stdio", "command": command[0], "args": &command[1..] }),
        );
        allow.push(format!("mcp__{}", server.name));
        deny.extend(
            server
                .deny
                .iter()
                .map(|tool| format!("mcp__{}__{tool}", server.name)),
        );
    }
    if !servers.is_empty() {
        argv.extend([
            "--mcp-config".to_owned(),
            json!({ "mcpServers": servers }).to_string(),
        ]);
    }
    append(argv, "--allowedTools", &allow);
    append(argv, "--disallowedTools", &deny);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai6::directorates::section_00::loadout::{
        ACCEPT_MCP_DENY, ACCEPT_SANDBOX_WRITE, LoadoutMcp, LoadoutSandbox,
    };
    use serde_json::Value;

    /// Applies a loadout to a Run on a handler that applies all of it.
    fn go(
        argv: &mut Vec<String>,
        loadout: &RunLoadout,
        restricted: bool,
    ) -> Result<(), ProviderError> {
        apply_with(
            argv,
            loadout,
            &LoadoutSupport::full(),
            false,
            "/work",
            restricted,
        )
    }

    fn field_argv() -> Vec<String> {
        [
            "--allowedTools",
            "Read,Bash",
            "--disallowedTools",
            "WebFetch",
            "--settings",
            "{\"disableAllHooks\":false}",
        ]
        .map(str::to_owned)
        .to_vec()
    }

    fn files(deny: &[&str]) -> LoadoutMcp {
        LoadoutMcp {
            name: "files".to_owned(),
            command: vec!["mcp-files".to_owned(), "$WORKTREE/docs".to_owned()],
            deny: deny.iter().map(|tool| (*tool).to_owned()).collect(),
        }
    }

    fn profile(read_write: &[&str], read_only: &[&str], network: &[&str]) -> LoadoutSandbox {
        let own = |list: &[&str]| list.iter().map(|path| (*path).to_owned()).collect();
        LoadoutSandbox {
            name: "tight".to_owned(),
            read_write: own(read_write),
            read_only: own(read_only),
            network: own(network),
        }
    }

    fn value_after(argv: &[String], flag: &str) -> String {
        let at = argv.iter().position(|arg| arg == flag).expect(flag);
        argv[at + 1].clone()
    }

    #[test]
    fn a_servers_command_deny_list_and_tools_reach_the_flags() {
        let mut argv = field_argv();
        let loadout = RunLoadout {
            mcp_servers: vec![files(&["delete"])],
            ..RunLoadout::default()
        };
        go(&mut argv, &loadout, false).unwrap();
        let config: Value = serde_json::from_str(&value_after(&argv, "--mcp-config")).unwrap();
        assert_eq!(
            config,
            json!({"mcpServers": {"files": {
                "type": "stdio", "command": "mcp-files", "args": ["/work/docs"]
            }}})
        );
        assert_eq!(value_after(&argv, "--allowedTools"), "Read,Bash,mcp__files");
        assert_eq!(
            value_after(&argv, "--disallowedTools"),
            "WebFetch,mcp__files__delete"
        );
    }

    #[test]
    fn a_server_that_takes_a_station_name_is_refused_and_so_is_a_name_claude_rejects() {
        for name in ["ai6-cables", "has.dot"] {
            let mut server = files(&[]);
            server.name = name.to_owned();
            let loadout = RunLoadout {
                mcp_servers: vec![server],
                ..RunLoadout::default()
            };
            assert!(go(&mut field_argv(), &loadout, false).is_err(), "{name}");
        }
    }

    #[test]
    fn a_run_held_to_reading_takes_no_loadout() {
        let loadout = RunLoadout {
            mcp_servers: vec![files(&[])],
            ..RunLoadout::default()
        };
        let refused = go(&mut field_argv(), &loadout, true).unwrap_err();
        assert!(refused.to_string().contains("held to reading"), "{refused}");
        assert!(go(&mut field_argv(), &RunLoadout::default(), true).is_ok());
    }

    #[test]
    fn a_remote_hands_run_refuses_a_server_that_would_start_on_the_station() {
        let loadout = RunLoadout {
            mcp_servers: vec![files(&[])],
            ..RunLoadout::default()
        };
        let refused = apply_with(
            &mut field_argv(),
            &loadout,
            &LoadoutSupport::full(),
            true,
            "/work",
            false,
        )
        .unwrap_err();
        assert!(refused.to_string().contains("Theater"), "{refused}");
    }

    #[test]
    fn without_a_sandbox_the_profile_refuses_the_run_unless_both_parts_are_accepted() {
        let loadout = RunLoadout {
            sandbox: Some(profile(&["$WORKTREE"], &[], &[])),
            ..RunLoadout::default()
        };
        let refused = apply_with(
            &mut field_argv(),
            &loadout,
            &support(),
            false,
            "/work",
            false,
        )
        .unwrap_err();
        assert!(refused.to_string().contains("sandbox"), "{refused}");
        let accepted = RunLoadout {
            accepted: vec![
                ACCEPT_SANDBOX_WRITE.to_owned(),
                ai6::ACCEPT_SANDBOX_NETWORK.to_owned(),
            ],
            ..loadout
        };
        let mut argv = field_argv();
        apply_with(&mut argv, &accepted, &support(), false, "/work", false).unwrap();
        assert!(
            !argv.iter().any(|arg| arg.contains("sandbox")),
            "an unapplied profile adds nothing: {argv:?}"
        );
    }

    #[test]
    fn a_deny_list_is_enforced_so_nothing_is_reported() {
        let loadout = RunLoadout {
            mcp_servers: vec![files(&["delete"])],
            accepted: vec![ACCEPT_MCP_DENY.to_owned()],
            ..RunLoadout::default()
        };
        let mut argv = field_argv();
        go(&mut argv, &loadout, false).unwrap();
        assert!(value_after(&argv, "--disallowedTools").contains("mcp__files__delete"));
    }
}
