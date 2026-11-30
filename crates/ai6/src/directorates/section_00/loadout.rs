//! What a Run's loadout hands its harness (MCP servers and a sandbox profile), and what a
//! handler declares it can apply.
//!
//! A part a handler cannot apply is never dropped silently: [`RunLoadout::check`] refuses the
//! Run naming the part and the handler's reason, unless the loadout accepts that part as
//! unenforced (`[loadout.<agent>] accept`), which is then reported as a weakening.

use guatiao::{FromValue, Schema, ToValue};
use serde::{Deserialize, Serialize};

/// The names of the Station's own MCP servers, which a loadout's servers may not take.
pub const RESERVED_SERVERS: [&str; 2] = ["ai6-cables", "ai6-theater"];

/// `accept` value: a server's `deny` list may go unenforced.
pub const ACCEPT_MCP_DENY: &str = "mcp_deny_unenforced";
/// `accept` value: the profile's write limits (`read_write`, `read_only`) may go unenforced.
pub const ACCEPT_SANDBOX_WRITE: &str = "sandbox_write_unenforced";
/// `accept` value: the profile's network limit may go unenforced.
pub const ACCEPT_SANDBOX_NETWORK: &str = "sandbox_network_unenforced";

/// Every value `accept` takes.
pub const ACCEPTABLE: [&str; 3] = [
    ACCEPT_MCP_DENY,
    ACCEPT_SANDBOX_WRITE,
    ACCEPT_SANDBOX_NETWORK,
];

/// One MCP server of a loadout, started by the harness as a command on the host it runs on.
#[derive(ToValue, FromValue, Schema, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct LoadoutMcp {
    /// The name the harness knows the server by.
    pub name: String,
    /// The program and its arguments.
    pub command: Vec<String>,
    /// Tools of the server the Run may not call.
    #[map(default)]
    #[serde(default)]
    pub deny: Vec<String>,
}

impl LoadoutMcp {
    /// The command with `$WORKTREE` (a whole argument, or its start before a `/`) read as
    /// `working_directory`.
    pub fn command_in(&self, working_directory: &str) -> Vec<String> {
        let root = working_directory.trim_end_matches(['/', '\\']);
        self.command
            .iter()
            .map(|part| match part.strip_prefix("$WORKTREE") {
                Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("{root}{rest}"),
                _ => part.clone(),
            })
            .collect()
    }
}

/// A loadout's sandbox profile, as declared: paths may still name `$WORKTREE`.
#[derive(ToValue, FromValue, Schema, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct LoadoutSandbox {
    /// The profile's name.
    pub name: String,
    /// Where the Run may write: `$WORKTREE`, `$WORKTREE/<path>` or an absolute path. Nothing
    /// else is writable.
    #[map(default)]
    #[serde(default)]
    pub read_write: Vec<String>,
    /// Paths inside those that stay unwritable, in the same form.
    #[map(default)]
    #[serde(default)]
    pub read_only: Vec<String>,
    /// The hosts the Run may reach; empty is no network.
    #[map(default)]
    #[serde(default)]
    pub network: Vec<String>,
}

/// A profile with its paths resolved against the Run's working directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedSandbox {
    /// Absolute paths the Run may write.
    pub read_write: Vec<String>,
    /// Absolute paths inside those that stay unwritable.
    pub read_only: Vec<String>,
    /// The hosts the Run may reach; empty is none.
    pub network: Vec<String>,
}

impl LoadoutSandbox {
    /// The profile's paths for a Run working in `working_directory`.
    ///
    /// # Errors
    ///
    /// A path that is neither `$WORKTREE`, under it, nor absolute, or that has a `.` or `..`
    /// component.
    pub fn resolve(&self, working_directory: &str) -> Result<ResolvedSandbox, String> {
        let root = working_directory.trim_end_matches(['/', '\\']);
        let one = |declared: &str| -> Result<String, String> {
            let refused = |why: &str| format!("sandbox {:?}: path {declared:?} {why}", self.name);
            let rest = if declared == "$WORKTREE" {
                return Ok(root.to_owned());
            } else if let Some(rest) = declared.strip_prefix("$WORKTREE/") {
                format!("{root}/{}", rest.trim_end_matches('/'))
            } else if is_absolute(declared) {
                declared.trim_end_matches('/').to_owned()
            } else {
                return Err(refused("is neither $WORKTREE, under it, nor absolute"));
            };
            if rest
                .split(['/', '\\'])
                .any(|part| part == ".." || part == ".")
            {
                return Err(refused("has a `.` or `..` component"));
            }
            Ok(rest)
        };
        Ok(ResolvedSandbox {
            read_write: self
                .read_write
                .iter()
                .map(|p| one(p))
                .collect::<Result<_, _>>()?,
            read_only: self
                .read_only
                .iter()
                .map(|p| one(p))
                .collect::<Result<_, _>>()?,
            network: self.network.clone(),
        })
    }
}

fn is_absolute(path: &str) -> bool {
    path.starts_with('/')
        || path.as_bytes().get(..3).is_some_and(|head| {
            head[0].is_ascii_alphabetic() && head[1] == b':' && matches!(head[2], b'/' | b'\\')
        })
}

/// What a Run's loadout hands the harness, decided by the Station and applied by the handler.
/// Empty for a Run whose Agent has no loadout, and for a review, an assistant or a charge.
#[derive(
    ToValue, FromValue, Schema, Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Default,
)]
#[map(crate = ::guatiao)]
pub struct RunLoadout {
    /// The MCP servers the harness starts, in the loadout's order.
    #[map(default)]
    #[serde(default)]
    pub mcp_servers: Vec<LoadoutMcp>,
    /// The sandbox profile the harness runs its tools in.
    #[serde(default)]
    pub sandbox: Option<LoadoutSandbox>,
    /// The parts the loadout accepts as unenforced ([`ACCEPTABLE`]).
    #[map(default)]
    #[serde(default)]
    pub accepted: Vec<String>,
}

/// What a handler can apply of a [`RunLoadout`]: `None` for a part it applies, else why not.
#[derive(ToValue, FromValue, Schema, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct LoadoutSupport {
    /// Starting a stdio MCP server of the loadout.
    pub mcp: Option<String>,
    /// Keeping the Run from the tools a server's `deny` names.
    pub mcp_deny: Option<String>,
    /// Limiting the tools' writes to the profile's paths.
    pub sandbox_write: Option<String>,
    /// Giving the tools no network.
    pub sandbox_no_network: Option<String>,
    /// Limiting the tools' network to the profile's hosts.
    pub sandbox_hosts: Option<String>,
}

impl LoadoutSupport {
    /// A handler that applies none of it, for one reason.
    pub fn none(reason: impl Into<String>) -> Self {
        let reason = reason.into();
        Self {
            mcp: Some(reason.clone()),
            mcp_deny: Some(reason.clone()),
            sandbox_write: Some(reason.clone()),
            sandbox_no_network: Some(reason.clone()),
            sandbox_hosts: Some(reason),
        }
    }

    /// A handler that applies all of it.
    pub fn full() -> Self {
        Self {
            mcp: None,
            mcp_deny: None,
            sandbox_write: None,
            sandbox_no_network: None,
            sandbox_hosts: None,
        }
    }
}

impl RunLoadout {
    /// Whether the loadout hands the harness nothing.
    pub fn is_empty(&self) -> bool {
        self.mcp_servers.is_empty() && self.sandbox.is_none()
    }

    /// Whether `part` ([`ACCEPTABLE`]) is accepted as unenforced.
    pub fn accepts(&self, part: &str) -> bool {
        self.accepted.iter().any(|accepted| accepted == part)
    }

    /// Decides whether a handler that declares `support` may start this loadout's Run.
    /// `remote_hands` is set when the harness works through a Theater's tools from the Station,
    /// where a server or a sandbox of the harness would be the Station's, not the Theater's.
    ///
    /// Answers the weakenings to report, one line each: a part the handler cannot apply that the
    /// loadout accepts as unenforced.
    ///
    /// # Errors
    ///
    /// The part, and why it cannot be applied, in a sentence.
    pub fn check(
        &self,
        support: &LoadoutSupport,
        remote_hands: bool,
    ) -> Result<Vec<String>, String> {
        const THEATER: &str = "the harness works through a Theater's tools from the Station, so what it \
                               started or ran itself would be the Station's";
        let mut weakened = Vec::new();
        let mut names = Vec::new();
        for server in &self.mcp_servers {
            if RESERVED_SERVERS.contains(&server.name.as_str()) {
                return Err(format!(
                    "MCP server {:?} takes the name of one of the Station's own",
                    server.name
                ));
            }
            if names.contains(&server.name) {
                return Err(format!("MCP server {:?} is named twice", server.name));
            }
            names.push(server.name.clone());
            if server
                .command
                .first()
                .is_none_or(|program| program.trim().is_empty())
            {
                return Err(format!("MCP server {:?} has no command", server.name));
            }
            let unstartable = if remote_hands {
                Some(THEATER.to_owned())
            } else {
                support.mcp.clone()
            };
            if let Some(why) = unstartable {
                return Err(format!(
                    "MCP server {:?} cannot be started on this handler: {why}",
                    server.name
                ));
            }
            if !server.deny.is_empty()
                && let Some(why) = &support.mcp_deny
            {
                if !self.accepts(ACCEPT_MCP_DENY) {
                    return Err(format!(
                        "this handler cannot keep the Run from MCP server {:?}'s denied tools ({}): \
                         {why}; the loadout may accept it with accept = [\"{ACCEPT_MCP_DENY}\"]",
                        server.name,
                        server.deny.join(", ")
                    ));
                }
                weakened.push(format!(
                    "MCP server {:?}: the denied tools ({}) are not kept from the Run: {why}",
                    server.name,
                    server.deny.join(", ")
                ));
            }
        }
        if let Some(sandbox) = &self.sandbox {
            let write = if remote_hands {
                Some(THEATER.to_owned())
            } else {
                support.sandbox_write.clone()
            };
            let network = if remote_hands {
                Some(THEATER.to_owned())
            } else if sandbox.network.is_empty() {
                support.sandbox_no_network.clone()
            } else {
                support.sandbox_hosts.clone()
            };
            for (part, why, what) in [
                (ACCEPT_SANDBOX_WRITE, write, "write limit"),
                (ACCEPT_SANDBOX_NETWORK, network, "network limit"),
            ] {
                let Some(why) = why else { continue };
                if !self.accepts(part) {
                    return Err(format!(
                        "this handler cannot apply the {what} of sandbox {:?}: {why}; the loadout may accept \
                         it with accept = [\"{part}\"]",
                        sandbox.name
                    ));
                }
                weakened.push(format!(
                    "sandbox {:?}: the {what} is not applied: {why}",
                    sandbox.name
                ));
            }
        }
        Ok(weakened)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(name: &str, deny: &[&str]) -> LoadoutMcp {
        LoadoutMcp {
            name: name.to_owned(),
            command: vec!["tool-server".to_owned(), "--flag".to_owned()],
            deny: deny.iter().map(|tool| (*tool).to_owned()).collect(),
        }
    }

    fn profile(read_write: &[&str], network: &[&str]) -> LoadoutSandbox {
        LoadoutSandbox {
            name: "tight".to_owned(),
            read_write: read_write.iter().map(|path| (*path).to_owned()).collect(),
            read_only: Vec::new(),
            network: network.iter().map(|host| (*host).to_owned()).collect(),
        }
    }

    #[test]
    fn paths_resolve_against_the_working_directory_and_nothing_else() {
        let resolved = LoadoutSandbox {
            read_only: vec!["$WORKTREE/.git".to_owned()],
            ..profile(&["$WORKTREE", "$WORKTREE/out/", "/var/scratch"], &[])
        }
        .resolve("/work/tree/")
        .unwrap();
        assert_eq!(
            resolved.read_write,
            ["/work/tree", "/work/tree/out", "/var/scratch"]
        );
        assert_eq!(resolved.read_only, ["/work/tree/.git"]);
        for bad in ["relative/dir", "$WORKTREE/../x", "/a/../b", "$WORKTREEX"] {
            assert!(profile(&[bad], &[]).resolve("/work/tree").is_err(), "{bad}");
        }
    }

    #[test]
    fn a_loadout_a_handler_can_apply_has_nothing_to_report() {
        let loadout = RunLoadout {
            mcp_servers: vec![server("files", &["delete"])],
            sandbox: Some(profile(&["$WORKTREE"], &[])),
            accepted: Vec::new(),
        };
        assert_eq!(
            loadout.check(&LoadoutSupport::full(), false),
            Ok(Vec::new())
        );
        assert!(RunLoadout::default().is_empty() && !loadout.is_empty());
    }

    #[test]
    fn a_part_a_handler_cannot_apply_refuses_the_run_unless_the_loadout_accepts_it() {
        let loadout = RunLoadout {
            mcp_servers: vec![server("files", &["delete"])],
            sandbox: Some(profile(&["$WORKTREE"], &["example.org"])),
            accepted: Vec::new(),
        };
        let support = LoadoutSupport {
            mcp_deny: Some("it has no tool filter".to_owned()),
            sandbox_hosts: Some("it keeps no host list".to_owned()),
            ..LoadoutSupport::full()
        };
        let refused = loadout.check(&support, false).unwrap_err();
        assert!(
            refused.contains("\"files\"") && refused.contains("no tool filter"),
            "{refused}"
        );
        let deny_accepted = RunLoadout {
            accepted: vec![ACCEPT_MCP_DENY.to_owned()],
            ..loadout.clone()
        };
        let refused = deny_accepted.check(&support, false).unwrap_err();
        assert!(
            refused.contains("no host list") && refused.contains(ACCEPT_SANDBOX_NETWORK),
            "{refused}"
        );
        let all = RunLoadout {
            accepted: vec![
                ACCEPT_MCP_DENY.to_owned(),
                ACCEPT_SANDBOX_NETWORK.to_owned(),
            ],
            ..loadout
        };
        let reported = all.check(&support, false).unwrap();
        assert_eq!(reported.len(), 2, "{reported:?}");
        assert!(reported[0].contains("delete"), "{reported:?}");
        assert!(reported[1].contains("no host list"), "{reported:?}");
    }

    #[test]
    fn an_mcp_server_the_handler_cannot_start_is_never_accepted_away() {
        let loadout = RunLoadout {
            mcp_servers: vec![server("files", &[])],
            accepted: ACCEPTABLE.map(str::to_owned).to_vec(),
            ..RunLoadout::default()
        };
        let refused = loadout
            .check(&LoadoutSupport::none("it takes no stdio server"), false)
            .unwrap_err();
        assert!(refused.contains("it takes no stdio server"), "{refused}");
    }

    #[test]
    fn a_server_may_not_take_a_station_name_or_a_name_twice() {
        for servers in [
            vec![server("ai6-cables", &[])],
            vec![server("ai6-theater", &[])],
            vec![server("a", &[]), server("a", &[])],
        ] {
            let loadout = RunLoadout {
                mcp_servers: servers,
                ..RunLoadout::default()
            };
            assert!(loadout.check(&LoadoutSupport::full(), false).is_err());
        }
    }

    #[test]
    fn remote_hands_runs_apply_neither_servers_nor_a_sandbox_of_the_harness() {
        let servers = RunLoadout {
            mcp_servers: vec![server("files", &[])],
            ..RunLoadout::default()
        };
        assert!(
            servers
                .check(&LoadoutSupport::full(), true)
                .unwrap_err()
                .contains("Theater")
        );
        let sandboxed = RunLoadout {
            sandbox: Some(profile(&["$WORKTREE"], &[])),
            ..RunLoadout::default()
        };
        assert!(sandboxed.check(&LoadoutSupport::full(), true).is_err());
        let accepted = RunLoadout {
            accepted: vec![
                ACCEPT_SANDBOX_WRITE.to_owned(),
                ACCEPT_SANDBOX_NETWORK.to_owned(),
            ],
            ..sandboxed
        };
        assert_eq!(
            accepted.check(&LoadoutSupport::full(), true).unwrap().len(),
            2
        );
    }
}
