//! A Mission thread's loadout on Codex: its MCP servers as `mcp_servers.<name>` overrides of the
//! app server, a server's `deny` list as `disabled_tools`.

use std::collections::BTreeMap;

use ai6::directorates::section_00::loadout::{LoadoutSupport, RunLoadout};
use ai6::guatiao::Status;
use ai6::guatiao::library::ProviderError;

use crate::{internal, is_remote_hands, refuse};

const NO_SANDBOX: &str = "this handler applies no sandbox profile to Codex";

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

/// What a loadout adds to a thread.
#[derive(Debug, Clone, Default)]
pub(crate) struct Applied {
    /// `-c` overrides of the app server, after `app-server`.
    pub(crate) overrides: Vec<String>,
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
    loadout: &RunLoadout,
    environment: &BTreeMap<String, String>,
    cwd: &str,
    restricted: bool,
) -> Result<Applied, ProviderError> {
    apply_with(
        loadout,
        &support(),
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
        eprintln!("ai6: weakening: {line}");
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
    Ok(Applied { overrides })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai6::directorates::section_00::loadout::{
        ACCEPT_SANDBOX_NETWORK, ACCEPT_SANDBOX_WRITE, LoadoutMcp, LoadoutSandbox,
    };

    fn files(deny: &[&str]) -> LoadoutMcp {
        LoadoutMcp {
            name: "files".to_owned(),
            command: vec!["mcp-files".to_owned(), "$WORKTREE/docs".to_owned()],
            deny: deny.iter().map(|tool| (*tool).to_owned()).collect(),
        }
    }

    fn sandboxed() -> RunLoadout {
        RunLoadout {
            sandbox: Some(LoadoutSandbox {
                name: "tight".to_owned(),
                read_write: vec!["$WORKTREE".to_owned()],
                read_only: Vec::new(),
                network: Vec::new(),
            }),
            ..RunLoadout::default()
        }
    }

    fn go(loadout: &RunLoadout) -> Result<Applied, ProviderError> {
        apply_with(loadout, &support(), false, "/work", false)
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
    }

    #[test]
    fn a_sandbox_profile_is_refused_not_dropped_unless_accepted_away() {
        let refused = go(&sandboxed()).unwrap_err();
        assert!(
            refused.to_string().contains("no sandbox profile"),
            "{refused}"
        );
        assert!(
            refused.to_string().contains(ACCEPT_SANDBOX_WRITE),
            "{refused}"
        );
        let accepted = RunLoadout {
            accepted: vec![
                ACCEPT_SANDBOX_WRITE.to_owned(),
                ACCEPT_SANDBOX_NETWORK.to_owned(),
            ],
            ..sandboxed()
        };
        assert!(go(&accepted).unwrap().overrides.is_empty());
    }

    #[test]
    fn a_restricted_thread_and_a_theater_run_take_no_loadout() {
        let loadout = RunLoadout {
            mcp_servers: vec![files(&[])],
            ..RunLoadout::default()
        };
        assert!(apply_with(&loadout, &support(), false, "/work", true).is_err());
        assert!(apply_with(&loadout, &support(), true, "/work", false).is_err());
    }
}
