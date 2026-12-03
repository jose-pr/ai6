//! The directory that gives one launch of agy its agent, MCP servers and hook.
//!
//! agy has no flag for any of the three: `--settings` refuses `mcpServers` and does not read hooks,
//! and the user's own files are shared by every Run of that OS user. It does read a workspace's
//! `.agents/`, and `--add-dir` makes this directory a workspace outside the checkout. agy keeps
//! workspaces in path order and runs commands in the first, so this directory is named after the
//! working directory with a suffix, which sorts after it (agy 1.4.12 on Linux).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ai6::guatiao::Status;
use ai6::guatiao::library::ProviderError;
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use ai6::RunOverlays;

use crate::{Plan, internal, refuse};

/// A harness document whose members keep their insertion order, including on replacement.
#[derive(Debug, Clone)]
pub(crate) struct Ordered<T>(pub(crate) Vec<(String, T)>);

impl<T> Default for Ordered<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T> Ordered<T> {
    fn insert(&mut self, key: String, item: T) {
        if let Some((_, held)) = self.0.iter_mut().find(|(name, _)| *name == key) {
            *held = item;
        } else {
            self.0.push((key, item));
        }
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
                while let Some((key, item)) = map.next_entry()? {
                    members.insert(key, item);
                }
                Ok(members)
            }
        }
        deserializer.deserialize_map(Members(std::marker::PhantomData))
    }
}

const AGENT_DESCRIPTION: &str = "An AI6 Agent's Run, with the tools AI6 chose for it.";

static SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// One launch's directory, removed when dropped.
#[derive(Debug)]
pub(crate) struct RunFiles {
    path: PathBuf,
    agent: String,
    skills: Option<PathBuf>,
}

impl RunFiles {
    /// Makes the directory beside `working_directory`, and in it the agent file (which a resumed
    /// conversation does not read, keeping the agent of its first launch), the MCP config with the
    /// plan's servers' URLs and tokens, and the hook.
    pub(crate) fn create(
        working_directory: &str,
        plan: &Plan,
        mcp_timeout_secs: i64,
        hooks: Option<&impl Serialize>,
        context: &str,
        overlays: &RunOverlays,
    ) -> Result<Self, ProviderError> {
        let unique = unique_suffix();
        let root = working_directory.trim_end_matches(['/', '\\']);
        let path = PathBuf::from(format!("{root}.ai6-agy-{unique}"));
        let agent = format!("ai6-{unique}");
        create_private_dir(&path).map_err(|error| {
            refuse(
                Status::GUATIAO_ERR_INTERNAL,
                format!("the Run's directory {}: {error}", path.display()),
            )
        })?;
        let mut files = Self {
            path,
            agent,
            skills: None,
        };
        let dot_agents = files.path.join(".agents");
        create_private_dir(&dot_agents).map_err(internal)?;
        let agent_dir = dot_agents.join("agents").join(&files.agent);
        std::fs::create_dir_all(&agent_dir).map_err(internal)?;
        write_private(
            &agent_dir.join("agent.md"),
            agent_file(&files.agent, plan, context).as_bytes(),
        )?;
        if !plan.servers.is_empty() {
            let config = mcp_config(plan, mcp_timeout_secs)?;
            write_private(
                &dot_agents.join("mcp_config.json"),
                &serde_json::to_vec(&config).map_err(internal)?,
            )?;
        }
        if let Some(hooks) = hooks {
            write_private(
                &dot_agents.join("hooks.json"),
                &serde_json::to_vec(hooks).map_err(internal)?,
            )?;
        }
        files.skills = copy_skills(root, &unique, overlays)?;
        Ok(files)
    }

    /// The second workspace, which holds the overlays' skills, when the launch has any.
    pub(crate) fn skills_text(&self) -> Option<String> {
        self.skills
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned())
    }

    pub(crate) fn path_text(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }

    pub(crate) fn agent_name(&self) -> &str {
        &self.agent
    }
}

impl Drop for RunFiles {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
        if let Some(skills) = &self.skills {
            let _ = std::fs::remove_dir_all(skills);
        }
    }
}

/// Copies each overlay skill agy may load into `<working directory>.ai6-agy-skills-<unique>`, as
/// `skills/<name>/` in its `.agents` directory. agy 1.4.12 lists a workspace's skills with an `--agent` too, and reads
/// one with `read_file`, so the directory holds nothing else: the Run's own, which holds the MCP
/// tokens, stays denied to the file tools. Its name extends the working directory's, as that one's
/// does, to sort after it.
fn copy_skills(
    root: &str,
    unique: &str,
    overlays: &RunOverlays,
) -> Result<Option<PathBuf>, ProviderError> {
    let native: Vec<_> = overlays
        .skills
        .iter()
        .filter(|skill| skill.native)
        .collect();
    if native.is_empty() {
        return Ok(None);
    }
    let path = PathBuf::from(format!("{root}.ai6-agy-skills-{unique}"));
    for skill in native {
        let copied = copy_tree(
            Path::new(&skill.path),
            &path.join(".agents").join("skills").join(&skill.name),
        );
        if let Err(error) = copied {
            let _ = std::fs::remove_dir_all(&path);
            return Err(refuse(
                Status::GUATIAO_ERR_INTERNAL,
                format!("overlay skill {:?}: {error}", skill.name),
            ));
        }
    }
    Ok(Some(path))
}

/// Copies the regular files under `from`, which the Station's store holds with no link in it.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else if kind.is_file() {
            std::fs::write(&target, std::fs::read(entry.path())?)?;
        }
    }
    Ok(())
}

/// The agent file: its frontmatter fixes the tools, its body is the system prompt. agy turns each
/// H1 into a tag of the system prompt and keeps the rest as written, so context with headings of
/// its own or `---` lines arrives whole.
fn agent_file(name: &str, plan: &Plan, context: &str) -> String {
    let tools = plan.tools.join(", ");
    format!(
        "---\nname: {name}\ndescription: {AGENT_DESCRIPTION}\ntools: [{tools}]\nmainAgent: true\n\
         subagent: false\ninheritMcp: {}\n---\n# System Prompt\n{context}\n",
        plan.inherit_mcp
    )
}

/// The prefix of the Theater tools' environment variables.
const THEATER_PREFIX: &str = "AI6_THEATER_MCP";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct McpConfig {
    mcp_servers: Ordered<McpServer>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct McpServer {
    server_url: String,
    headers: McpHeaders,
    #[serde(skip_serializing_if = "Option::is_none")]
    timeout_seconds: Option<TimeoutSeconds>,
}

#[derive(Serialize)]
struct McpHeaders {
    #[serde(rename = "Authorization")]
    authorization: String,
}

#[derive(Serialize)]
#[serde(untagged)]
enum TimeoutSeconds {
    Operator(i64),
    Theater(u64),
}

/// Seconds agy waits for a Theater tool call (its own limit is 180 s, which would end a longer
/// `theater_run`): the Station's `AI6_THEATER_MCP_TIMEOUT_MS`, rounded up.
fn theater_timeout_secs(plan: &Plan) -> Option<u64> {
    let millis: u64 = plan
        .endpoints
        .get("AI6_THEATER_MCP_TIMEOUT_MS")?
        .parse()
        .ok()?;
    Some(millis.div_ceil(1000).max(1))
}

/// agy's `mcp_config.json`, which expands no `${VARIABLE}` in a URL or a header (agy 1.4.12 sent the
/// text as written), so it holds the values. A positive `mcp_timeout_secs` applies to every
/// server and is the operator's choice; at 0 the Theater server gets the Station's own timeout.
fn mcp_config(plan: &Plan, timeout_secs: i64) -> Result<McpConfig, ProviderError> {
    let mut mcp_servers = Ordered::default();
    for (name, prefix) in &plan.servers {
        let url = plan_value(plan, prefix, "URL")?;
        let token = plan_value(plan, prefix, "TOKEN")?;
        let timeout_seconds = if timeout_secs != 0 {
            Some(TimeoutSeconds::Operator(timeout_secs))
        } else if prefix == THEATER_PREFIX {
            theater_timeout_secs(plan).map(TimeoutSeconds::Theater)
        } else {
            None
        };
        mcp_servers.insert(
            name.clone(),
            McpServer {
                server_url: url,
                headers: McpHeaders {
                    authorization: format!("Bearer {token}"),
                },
                timeout_seconds,
            },
        );
    }
    Ok(McpConfig { mcp_servers })
}

fn plan_value(plan: &Plan, prefix: &str, part: &str) -> Result<String, ProviderError> {
    plan.endpoints
        .get(&format!("{prefix}_{part}"))
        .cloned()
        .ok_or_else(|| {
            refuse(
                Status::GUATIAO_ERR_BAD_VALUE,
                format!("the environment carries no {prefix}_{part}"),
            )
        })
}

fn unique_suffix() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    format!(
        "{:x}-{:x}-{:x}",
        std::process::id(),
        nanos,
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    )
}

#[cfg(unix)]
fn create_private_dir(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(path)
}

#[cfg(not(unix))]
fn create_private_dir(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir(path)
}

#[cfg(unix)]
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), ProviderError> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .and_then(|mut file| file.write_all(bytes))
        .map_err(internal)
}

#[cfg(not(unix))]
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), ProviderError> {
    std::fs::write(path, bytes).map_err(internal)
}
