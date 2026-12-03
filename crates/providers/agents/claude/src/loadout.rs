//! A Mission Run's loadout on Claude Code: its MCP servers as `--mcp-config` entries, a server's
//! `deny` list as `--disallowedTools` rules, and its sandbox profile as Claude Code's own sandbox
//! settings and Edit rules.
//!
//! Claude Code's sandbox confines the commands the Run starts; its file tools are held by
//! permission rules. Commands may always write the working directory, so a profile that leaves the
//! working directory out of `read_write` is one this handler cannot hold, and refuses.

use std::collections::BTreeMap;

use ai6::directorates::section_00::loadout::{ACCEPT_SANDBOX_WRITE, LoadoutSupport, RunLoadout};
use ai6::guatiao::Status;
use ai6::guatiao::library::ProviderError;

use super::settings::{
    LoadoutFilesystem, LoadoutNetwork, LoadoutSandbox, McpConfig, McpServer, Sandbox,
    SettingsDocument, StdioServer,
};
use super::{refuse, script_sandbox_missing};

/// What this handler applies of a loadout where its harness runs with `path`.
pub(crate) fn support(path: Option<std::ffi::OsString>) -> LoadoutSupport {
    let sandbox = script_sandbox_missing(std::env::consts::OS, path);
    LoadoutSupport {
        mcp: None,
        mcp_deny: None,
        sandbox_write: sandbox.clone(),
        sandbox_no_network: sandbox.clone(),
        sandbox_hosts: sandbox,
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

/// Puts `extra` into the Run's `--settings` document, which a Mission's Run may already have.
///
/// # Errors
///
/// The Run's `--settings` is not a document this handler can carry whole: a second one would
/// shadow it, and the gate in it.
fn merge_settings(argv: &mut Vec<String>, extra: SettingsDocument) -> Result<(), ProviderError> {
    if extra.is_empty() {
        return Ok(());
    }
    if let Some(at) = argv.iter().position(|arg| arg == "--settings")
        && let Some(text) = argv.get(at + 1)
    {
        let mut held = SettingsDocument::parse(text).ok_or_else(|| {
            refuse(
                Status::GUATIAO_ERR_BAD_VALUE,
                "the Run's --settings is not a settings document this handler can add its \
                 sandbox to",
            )
        })?;
        held.merge(extra);
        argv[at + 1] = held.to_text();
        return Ok(());
    }
    argv.extend(["--settings".to_owned(), extra.to_text()]);
    Ok(())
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
    let path = environment
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("PATH"))
        .map(|(_, path)| std::ffi::OsString::from(path))
        .or_else(|| std::env::var_os("PATH"));
    let remote_hands = super::has_endpoint(environment, "AI6_THEATER_MCP");
    apply_with(
        argv,
        loadout,
        &support(path),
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
        eprintln!("ai6: warning: Claude Code loadout: {line}");
    }
    let mut servers = McpConfig::default();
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
        servers.add(
            &server.name,
            McpServer::Stdio(StdioServer::new(&command[0], &command[1..])),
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
        argv.extend(["--mcp-config".to_owned(), servers.to_text()]);
    }
    let mut settings = SettingsDocument::default();
    if let Some(profile) = &loadout.sandbox {
        let resolved = profile
            .resolve(working_directory)
            .map_err(|reason| refuse(Status::GUATIAO_ERR_BAD_VALUE, reason))?;
        let root = working_directory.trim_end_matches(['/', '\\']);
        let (mut filesystem, mut network_rules) = (None, None);
        if support.sandbox_write.is_none() {
            if !resolved.read_write.iter().any(|path| path == root) {
                // Commands may always write the working directory under Claude Code's sandbox.
                if !loadout.accepts(ACCEPT_SANDBOX_WRITE) {
                    return Err(refuse(
                        Status::GUATIAO_ERR_UNSUPPORTED,
                        format!(
                            "sandbox {:?} leaves the working directory out of read_write, and \
                             Claude Code's sandbox always lets commands write it; the loadout may \
                             accept that with accept = [\"{ACCEPT_SANDBOX_WRITE}\"]",
                            profile.name
                        ),
                    ));
                }
                eprintln!(
                    "ai6: warning: sandbox {:?}: Claude Code always allows commands to write the working directory",
                    profile.name
                );
            }
            let outside: Vec<&String> = resolved
                .read_write
                .iter()
                .filter(|path| path.as_str() != root && !path.starts_with(&format!("{root}/")))
                .collect();
            filesystem = Some(LoadoutFilesystem {
                allow_write: outside.iter().map(|path| (*path).clone()).collect(),
                deny_write: resolved.read_only.clone(),
            });
            allow.extend(outside.iter().map(|path| format!("Edit(/{path}/**)")));
            deny.extend(
                resolved
                    .read_only
                    .iter()
                    .map(|path| format!("Edit(/{path}/**)")),
            );
        }
        let network = if resolved.network.is_empty() {
            support.sandbox_no_network.is_none()
        } else {
            support.sandbox_hosts.is_none()
        };
        if network {
            network_rules = Some(LoadoutNetwork {
                allowed_domains: resolved.network.clone(),
                strict_allowlist: true,
            });
        }
        if filesystem.is_some() || network_rules.is_some() {
            settings.set_sandbox(Sandbox::Loadout(LoadoutSandbox {
                filesystem,
                network: network_rules,
                enabled: true,
                fail_if_unavailable: true,
                allow_unsandboxed_commands: false,
            }));
        }
    }
    append(argv, "--allowedTools", &allow);
    append(argv, "--disallowedTools", &deny);
    merge_settings(argv, settings)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai6::directorates::section_00::loadout::{ACCEPT_MCP_DENY, LoadoutMcp, LoadoutSandbox};
    use serde_json::{Value, json};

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
    fn a_profile_becomes_claude_codes_sandbox_and_edit_rules() {
        let mut argv = field_argv();
        let loadout = RunLoadout {
            sandbox: Some(profile(
                &["$WORKTREE", "/var/scratch"],
                &["$WORKTREE/.git"],
                &["example.org"],
            )),
            ..RunLoadout::default()
        };
        go(&mut argv, &loadout, false).unwrap();
        let settings: Value = serde_json::from_str(&value_after(&argv, "--settings")).unwrap();
        assert_eq!(
            settings["disableAllHooks"],
            json!(false),
            "the gate's settings stay"
        );
        assert_eq!(
            settings["sandbox"],
            json!({
                "enabled": true,
                "failIfUnavailable": true,
                "allowUnsandboxedCommands": false,
                "filesystem": {
                    "allowWrite": ["/var/scratch"],
                    "denyWrite": ["/work/.git"]
                },
                "network": {"allowedDomains": ["example.org"], "strictAllowlist": true}
            })
        );
        assert_eq!(
            value_after(&argv, "--allowedTools"),
            "Read,Bash,Edit(//var/scratch/**)"
        );
        assert_eq!(
            value_after(&argv, "--disallowedTools"),
            "WebFetch,Edit(//work/.git/**)"
        );
    }

    #[test]
    fn a_profile_with_no_network_lists_no_domain_and_adds_a_settings_flag_when_there_is_none() {
        let mut argv = vec!["--allowedTools".to_owned(), "Read".to_owned()];
        let loadout = RunLoadout {
            sandbox: Some(profile(&["$WORKTREE"], &[], &[])),
            ..RunLoadout::default()
        };
        go(&mut argv, &loadout, false).unwrap();
        let settings: Value = serde_json::from_str(&value_after(&argv, "--settings")).unwrap();
        assert_eq!(
            settings["sandbox"]["network"],
            json!({"allowedDomains": [], "strictAllowlist": true})
        );
    }

    #[test]
    fn a_profile_that_leaves_the_working_directory_unwritable_is_refused_unless_accepted() {
        let loadout = RunLoadout {
            sandbox: Some(profile(&["$WORKTREE/out"], &[], &[])),
            ..RunLoadout::default()
        };
        let refused = go(&mut field_argv(), &loadout, false).unwrap_err();
        assert!(
            refused.to_string().contains("always lets commands write"),
            "{refused}"
        );
        let accepted = RunLoadout {
            accepted: vec![ACCEPT_SANDBOX_WRITE.to_owned()],
            ..loadout
        };
        go(&mut field_argv(), &accepted, false).unwrap();
    }

    #[test]
    fn without_a_sandbox_the_profile_refuses_the_run_unless_both_parts_are_accepted() {
        // A PATH with neither bwrap nor socat, whatever the host.
        let none = LoadoutSupport::none("Claude Code's sandbox needs bwrap, and it is not there");
        let loadout = RunLoadout {
            sandbox: Some(profile(&["$WORKTREE"], &[], &[])),
            ..RunLoadout::default()
        };
        let refused =
            apply_with(&mut field_argv(), &loadout, &none, false, "/work", false).unwrap_err();
        assert!(refused.to_string().contains("sandbox"), "{refused}");
        let accepted = RunLoadout {
            accepted: vec![
                ACCEPT_SANDBOX_WRITE.to_owned(),
                ai6::ACCEPT_SANDBOX_NETWORK.to_owned(),
            ],
            ..loadout
        };
        let mut argv = field_argv();
        apply_with(&mut argv, &accepted, &none, false, "/work", false).unwrap();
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

    /// The flags a loadout adds are fixed, with and without the settings a Mission's Run holds.
    #[test]
    fn the_flags_a_loadout_adds_are_fixed() {
        let mut text = String::new();
        let sandboxed = RunLoadout {
            mcp_servers: vec![files(&["delete", "move"]), {
                let mut other = files(&[]);
                other.name = "notes".to_owned();
                other
            }],
            sandbox: Some(profile(
                &["/work", "/scratch/a", "/work/sub"],
                &["/etc/shared"],
                &["docs.example", "*.pypi.org"],
            )),
            accepted: vec![ACCEPT_MCP_DENY.to_owned()],
        };
        let closed = RunLoadout {
            sandbox: Some(profile(&["/work"], &[], &[])),
            ..RunLoadout::default()
        };
        let mut gated = vec!["claude".to_owned()];
        let environment = BTreeMap::from([
            (
                "AI6_CABLE_MCP_URL".to_owned(),
                "https://station.example/mcp".to_owned(),
            ),
            ("AI6_CABLE_MCP_TOKEN".to_owned(), "cable-token".to_owned()),
            (
                ai6::directorates::section_00::gate::GATE_PROGRAM_ENV.to_owned(),
                "/opt/ai6/bin/ai6".to_owned(),
            ),
        ]);
        super::super::add_mission_settings(&mut gated, &environment, &Default::default());
        for (name, argv, loadout) in [
            (
                "bare argv, servers and a sandbox",
                vec!["claude".to_owned()],
                &sandboxed,
            ),
            (
                "gated argv, servers and a sandbox",
                gated.clone(),
                &sandboxed,
            ),
            ("gated argv, a sandbox with nothing outside", gated, &closed),
            ("the usual flags", field_argv(), &sandboxed),
        ] {
            let mut argv = argv;
            go(&mut argv, loadout, false).unwrap();
            text.push_str(&format!("== {name}\n"));
            for arg in &argv {
                text.push_str(&format!("{arg}\n"));
            }
        }
        crate::fixed::golden("loadout_flags.txt", &text);
    }

    /// A second `--settings` would shadow the first, and the gate in it, so a Run's settings that
    /// are not a document this handler can carry are refused.
    #[test]
    fn settings_a_sandbox_cannot_be_added_to_are_refused_not_doubled() {
        let loadout = RunLoadout {
            sandbox: Some(profile(&["/work"], &[], &[])),
            ..RunLoadout::default()
        };
        for held in ["{\"hooks\":3}", "[]", "not json"] {
            let mut argv = vec!["--settings".to_owned(), held.to_owned()];
            let refused = go(&mut argv, &loadout, false).unwrap_err();
            assert!(
                refused.to_string().contains("--settings"),
                "{held}: {refused}"
            );
            assert_eq!(argv, ["--settings", held], "{held}: nothing was added");
        }
    }
}
