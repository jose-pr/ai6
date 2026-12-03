//! The documents Claude Code is handed in its arguments: `--settings` and `--mcp-config`, and the
//! `initialize` request that makes it list its models.
//!
//! A settings document is the harness's own: its members keep the order they were given in, a key
//! this handler does not write is carried as it is (`Setting::Other`), and a merge replaces a key
//! where it stands. The handler writes `disableAllHooks`, `disableSkillShellExecution`, `hooks`,
//! `permissions` and `sandbox`.

use ai6::wire::OpaqueJson;
use serde::de::{self, Deserializer, MapAccess, Visitor};
use serde::ser::{SerializeMap, Serializer};
use serde::{Deserialize, Serialize};

/// A JSON object whose members keep the order they were given in.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Ordered<T>(Vec<(String, T)>);

impl<T> Default for Ordered<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T> Ordered<T> {
    /// Sets `key`: where it stands when it is there, else after the others.
    pub(crate) fn insert(&mut self, key: impl Into<String>, item: T) {
        let key = key.into();
        match self.0.iter_mut().find(|(held, _)| *held == key) {
            Some((_, slot)) => *slot = item,
            None => self.0.push((key, item)),
        }
    }

    /// The member `key`, made by `make` after the others when it is not there.
    pub(crate) fn member_or_else(&mut self, key: &str, make: impl FnOnce() -> T) -> &mut T {
        let at = match self.0.iter().position(|(held, _)| held == key) {
            Some(at) => at,
            None => {
                self.0.push((key.to_owned(), make()));
                self.0.len() - 1
            }
        };
        &mut self.0[at].1
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<T: Serialize> Serialize for Ordered<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.0.iter().map(|(key, item)| (key, item)))
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Ordered<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Members<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for Members<T> {
            type Value = Ordered<T>;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a JSON object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Ordered<T>, A::Error> {
                let mut members = Ordered::default();
                while let Some((key, item)) = map.next_entry::<String, T>()? {
                    members.insert(key, item);
                }
                Ok(members)
            }
        }
        deserializer.deserialize_map(Members(std::marker::PhantomData))
    }
}

/// One hook a settings document runs: `command` run with `args`, for `timeout` seconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HookCommand {
    #[serde(rename = "type")]
    kind: String,
    command: String,
    args: Vec<String>,
    timeout: u64,
    #[serde(rename = "onFailure", default, skip_serializing_if = "Option::is_none")]
    on_failure: Option<String>,
}

impl HookCommand {
    /// A command hook; with `block`, a hook that fails to run blocks the call
    /// (`onFailure`, Claude Code 2.1.295 or later).
    pub(crate) fn new(program: &str, args: Vec<String>, timeout: u64, block: bool) -> Self {
        Self {
            kind: "command".to_owned(),
            command: program.to_owned(),
            args,
            timeout,
            on_failure: block.then(|| "block".to_owned()),
        }
    }
}

/// The hooks of one event for the calls a matcher selects. The gates write the matcher first and
/// the overlays' hooks write it last; a group read back keeps the order it had.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct HookGroup {
    matcher: Option<String>,
    hooks: Vec<HookCommand>,
    hooks_first: bool,
}

impl HookGroup {
    /// A group for the tools `matcher` names, written matcher first.
    pub(crate) fn matching(matcher: &str, hooks: Vec<HookCommand>) -> Self {
        Self {
            matcher: Some(matcher.to_owned()),
            hooks,
            hooks_first: false,
        }
    }

    /// A group of an overlay's hooks, written hooks first, with a matcher for a tool event.
    pub(crate) fn of_overlay(hooks: Vec<HookCommand>, matcher: Option<&str>) -> Self {
        Self {
            matcher: matcher.map(str::to_owned),
            hooks,
            hooks_first: true,
        }
    }
}

impl Serialize for HookGroup {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(1 + usize::from(self.matcher.is_some())))?;
        if !self.hooks_first
            && let Some(matcher) = &self.matcher
        {
            map.serialize_entry("matcher", matcher)?;
        }
        map.serialize_entry("hooks", &self.hooks)?;
        if self.hooks_first
            && let Some(matcher) = &self.matcher
        {
            map.serialize_entry("matcher", matcher)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for HookGroup {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Members;
        impl<'de> Visitor<'de> for Members {
            type Value = HookGroup;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a hook group")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<HookGroup, A::Error> {
                let (mut matcher, mut hooks) = (None, None);
                let mut hooks_first = false;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "matcher" => {
                            hooks_first = hooks.is_some();
                            matcher = Some(map.next_value::<String>()?);
                        }
                        "hooks" => hooks = Some(map.next_value::<Vec<HookCommand>>()?),
                        _ => return Err(de::Error::unknown_field(&key, &["matcher", "hooks"])),
                    }
                }
                Ok(HookGroup {
                    matcher,
                    hooks: hooks.ok_or_else(|| de::Error::missing_field("hooks"))?,
                    hooks_first,
                })
            }
        }
        deserializer.deserialize_map(Members)
    }
}

/// The `permissions` the handler writes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Permissions {
    #[serde(rename = "blockReadsOutsideWorkingDirectories")]
    pub(crate) block_reads_outside_working_directories: bool,
}

/// The `sandbox` of an assistant's scripts, in the order that handler writes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ScriptSandbox {
    pub(crate) enabled: bool,
    #[serde(
        rename = "failIfUnavailable",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) fail_if_unavailable: Option<bool>,
    #[serde(
        rename = "autoAllowBashIfSandboxed",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) auto_allow_bash_if_sandboxed: Option<bool>,
    #[serde(
        rename = "allowUnsandboxedCommands",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) allow_unsandboxed_commands: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) filesystem: Option<ScriptFilesystem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) network: Option<ScriptNetwork>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) credentials: Option<Credentials>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ScriptFilesystem {
    #[serde(rename = "allowWrite")]
    pub(crate) allow_write: Vec<String>,
    #[serde(rename = "denyWrite")]
    pub(crate) deny_write: Vec<String>,
    #[serde(rename = "denyRead")]
    pub(crate) deny_read: Vec<String>,
    #[serde(rename = "allowRead")]
    pub(crate) allow_read: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ScriptNetwork {
    #[serde(rename = "allowedDomains")]
    pub(crate) allowed_domains: Vec<String>,
    #[serde(rename = "deniedDomains")]
    pub(crate) denied_domains: Vec<String>,
    #[serde(rename = "strictAllowlist")]
    pub(crate) strict_allowlist: bool,
}

/// What the sandbox hides from scripts: environment variables and files.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Credentials {
    #[serde(rename = "envVars")]
    pub(crate) env_vars: Vec<Denied>,
    pub(crate) files: Vec<DeniedFile>,
}

/// An environment variable the sandbox denies to scripts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Denied {
    pub(crate) name: String,
    pub(crate) mode: String,
}

/// A file or directory the sandbox denies to scripts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeniedFile {
    pub(crate) path: String,
    pub(crate) mode: String,
}

/// The `sandbox` a Mission's loadout writes, in the order that handler writes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LoadoutSandbox {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) filesystem: Option<LoadoutFilesystem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) network: Option<LoadoutNetwork>,
    pub(crate) enabled: bool,
    #[serde(rename = "failIfUnavailable")]
    pub(crate) fail_if_unavailable: bool,
    #[serde(rename = "allowUnsandboxedCommands")]
    pub(crate) allow_unsandboxed_commands: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LoadoutFilesystem {
    #[serde(rename = "allowWrite")]
    pub(crate) allow_write: Vec<String>,
    #[serde(rename = "denyWrite")]
    pub(crate) deny_write: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LoadoutNetwork {
    #[serde(rename = "allowedDomains")]
    pub(crate) allowed_domains: Vec<String>,
    #[serde(rename = "strictAllowlist")]
    pub(crate) strict_allowlist: bool,
}

/// Either shape of `sandbox`; a document read back is the loadout's when it has the loadout's
/// members only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum Sandbox {
    Loadout(LoadoutSandbox),
    Script(ScriptSandbox),
}

/// One member of a settings document.
#[derive(Debug, Clone, PartialEq)]
enum Setting {
    DisableAllHooks(bool),
    DisableSkillShellExecution(bool),
    Hooks(Ordered<Vec<HookGroup>>),
    Permissions(Permissions),
    Sandbox(Sandbox),
    /// A key this handler does not write, carried as it came.
    Other(String, OpaqueJson),
}

impl Setting {
    fn key(&self) -> &str {
        match self {
            Self::DisableAllHooks(_) => "disableAllHooks",
            Self::DisableSkillShellExecution(_) => "disableSkillShellExecution",
            Self::Hooks(_) => "hooks",
            Self::Permissions(_) => "permissions",
            Self::Sandbox(_) => "sandbox",
            Self::Other(key, _) => key,
        }
    }
}

/// A Claude Code settings document, as `--settings` takes it.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct SettingsDocument {
    settings: Vec<Setting>,
}

impl SettingsDocument {
    pub(crate) fn is_empty(&self) -> bool {
        self.settings.is_empty()
    }

    /// Sets a member where its key stands, or after the others.
    fn set(&mut self, setting: Setting) {
        match self
            .settings
            .iter_mut()
            .find(|held| held.key() == setting.key())
        {
            Some(held) => *held = setting,
            None => self.settings.push(setting),
        }
    }

    pub(crate) fn set_disable_all_hooks(&mut self, disabled: bool) {
        self.set(Setting::DisableAllHooks(disabled));
    }

    pub(crate) fn disable_skill_shell_execution(&mut self) {
        self.set(Setting::DisableSkillShellExecution(true));
    }

    pub(crate) fn set_permissions(&mut self, permissions: Permissions) {
        self.set(Setting::Permissions(permissions));
    }

    pub(crate) fn set_sandbox(&mut self, sandbox: Sandbox) {
        self.set(Setting::Sandbox(sandbox));
    }

    /// Adds `group` to the groups of `event`'s hooks, after the groups already there; the event
    /// and `hooks` are made after the other members when there are none yet.
    pub(crate) fn push_hook_group(&mut self, event: &str, group: HookGroup) {
        let at = match self
            .settings
            .iter()
            .position(|held| matches!(held, Setting::Hooks(_)))
        {
            Some(at) => at,
            None => {
                self.settings.push(Setting::Hooks(Ordered::default()));
                self.settings.len() - 1
            }
        };
        if let Setting::Hooks(events) = &mut self.settings[at] {
            events.member_or_else(event, Vec::new).push(group);
        }
    }

    /// Puts `other`'s members in: each replaces the member with its key, where that stands.
    pub(crate) fn merge(&mut self, other: Self) {
        for setting in other.settings {
            self.set(setting);
        }
    }

    /// The document as the text `--settings` takes.
    pub(crate) fn to_text(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// A document read from text; `None` when it is not a settings object this handler can carry
    /// whole (a member of a key it writes in another shape).
    pub(crate) fn parse(text: &str) -> Option<Self> {
        serde_json::from_str(text).ok()
    }
}

impl Serialize for SettingsDocument {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.settings.len()))?;
        for setting in &self.settings {
            match setting {
                Setting::DisableAllHooks(value) | Setting::DisableSkillShellExecution(value) => {
                    map.serialize_entry(setting.key(), value)?;
                }
                Setting::Hooks(events) => map.serialize_entry("hooks", events)?,
                Setting::Permissions(permissions) => {
                    map.serialize_entry("permissions", permissions)?;
                }
                Setting::Sandbox(sandbox) => map.serialize_entry("sandbox", sandbox)?,
                Setting::Other(key, held) => map.serialize_entry(key, held)?,
            }
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for SettingsDocument {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Members;
        impl<'de> Visitor<'de> for Members {
            type Value = SettingsDocument;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a settings object")
            }

            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<SettingsDocument, A::Error> {
                let mut settings = SettingsDocument::default();
                while let Some(key) = map.next_key::<String>()? {
                    settings.set(match key.as_str() {
                        "disableAllHooks" => Setting::DisableAllHooks(map.next_value()?),
                        "disableSkillShellExecution" => {
                            Setting::DisableSkillShellExecution(map.next_value()?)
                        }
                        "hooks" => Setting::Hooks(map.next_value()?),
                        "permissions" => Setting::Permissions(map.next_value()?),
                        "sandbox" => Setting::Sandbox(map.next_value()?),
                        _ => Setting::Other(key, map.next_value()?),
                    });
                }
                Ok(settings)
            }
        }
        deserializer.deserialize_map(Members)
    }
}

/// An HTTP MCP server whose URL and bearer token come from the environment, so the token never
/// appears in the command line.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct HttpServer {
    #[serde(rename = "type")]
    kind: &'static str,
    url: String,
    headers: Headers,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct Headers {
    #[serde(rename = "Authorization")]
    authorization: String,
}

impl HttpServer {
    pub(crate) fn from_environment(prefix: &str) -> Self {
        Self {
            kind: "http",
            url: format!("${{{prefix}_URL}}"),
            headers: Headers {
                authorization: format!("Bearer ${{{prefix}_TOKEN}}"),
            },
        }
    }
}

/// An MCP server Claude Code starts itself.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct StdioServer {
    #[serde(rename = "type")]
    kind: &'static str,
    command: String,
    args: Vec<String>,
}

impl StdioServer {
    pub(crate) fn new(command: &str, args: &[String]) -> Self {
        Self {
            kind: "stdio",
            command: command.to_owned(),
            args: args.to_vec(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub(crate) enum McpServer {
    Http(HttpServer),
    Stdio(StdioServer),
}

/// The `--mcp-config` document: the servers by name, in the order they were added.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub(crate) struct McpConfig {
    #[serde(rename = "mcpServers")]
    servers: Ordered<McpServer>,
}

impl McpConfig {
    pub(crate) fn add(&mut self, name: &str, server: McpServer) {
        self.servers.insert(name, server);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.servers.is_empty()
    }

    pub(crate) fn to_text(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// The control request that makes Claude Code answer `initialize`, with the models it lists.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct InitializeRequest<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    request_id: &'a str,
    request: InitializeBody,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct InitializeBody {
    subtype: &'static str,
}

impl<'a> InitializeRequest<'a> {
    pub(crate) fn new(request_id: &'a str) -> Self {
        Self {
            kind: "control_request",
            request_id,
            request: InitializeBody {
                subtype: "initialize",
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELD: &str = r#"{"model":"opus","env":{"A":"1","B":"2"},"disableAllHooks":true,"hooks":{"Stop":[{"hooks":[{"type":"command","command":"/bin/x","args":["a"],"timeout":3}],"matcher":"*"}],"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"/bin/y","args":[],"timeout":9,"onFailure":"block"}]}]},"extra":[3,1,2]}"#;

    #[test]
    fn a_merge_keeps_every_key_and_the_order_of_all_of_them() {
        let mut held = SettingsDocument::parse(HELD).unwrap();
        assert_eq!(held.to_text(), HELD, "a document reads back as it was");
        let mut ours = SettingsDocument::default();
        ours.set_disable_all_hooks(false);
        ours.set_sandbox(Sandbox::Loadout(LoadoutSandbox {
            filesystem: None,
            network: None,
            enabled: true,
            fail_if_unavailable: true,
            allow_unsandboxed_commands: false,
        }));
        held.merge(ours);
        assert_eq!(
            held.to_text(),
            HELD.replace("\"disableAllHooks\":true", "\"disableAllHooks\":false")
                .strip_suffix('}')
                .unwrap()
                .to_owned()
                + r#","sandbox":{"enabled":true,"failIfUnavailable":true,"allowUnsandboxedCommands":false}}"#
        );
    }

    #[test]
    fn a_group_added_to_an_event_goes_after_the_groups_there() {
        let mut held = SettingsDocument::parse(HELD).unwrap();
        held.push_hook_group(
            "PreToolUse",
            HookGroup::of_overlay(
                vec![HookCommand::new("/bin/z", vec!["q".to_owned()], 5, false)],
                Some("*"),
            ),
        );
        held.push_hook_group(
            "Stop",
            HookGroup::matching("", vec![HookCommand::new("/bin/w", Vec::new(), 1, true)]),
        );
        let text = held.to_text();
        assert!(
            text.contains(
                r#""PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"/bin/y","args":[],"timeout":9,"onFailure":"block"}]},{"hooks":[{"type":"command","command":"/bin/z","args":["q"],"timeout":5}],"matcher":"*"}]"#
            ),
            "{text}"
        );
        assert!(text.contains(r#"{"matcher":"","hooks":[{"type":"command","command":"/bin/w","args":[],"timeout":1,"onFailure":"block"}]}]"#));
    }

    #[test]
    fn a_member_of_a_key_it_writes_in_another_shape_is_not_a_document_to_carry() {
        for text in [
            r#"{"hooks":3}"#,
            r#"{"sandbox":{"surprise":true}}"#,
            r#"{"disableAllHooks":"no"}"#,
            r#"{"hooks":{"Stop":[{"hooks":[],"unknown":1}]}}"#,
            "[]",
            "not json",
        ] {
            assert_eq!(SettingsDocument::parse(text), None, "{text}");
        }
    }
}
