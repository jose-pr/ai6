//! The checks every `SKILL.md` AI6 delivers passes, whether Moneypenny's catalog or an
//! overlay issues it.

use std::path::Path;

use coqui_aos::{Document, Settings, read_front_matter};
use serde::{Deserialize, Deserializer};

use crate::bounds::Limit;

/// The `SKILL.md` front matter in `bytes`, read as AOS reads any front matter, its head bounded
/// by `head_bytes`; `None` when the file has none.
fn front_matter(bytes: &[u8], head_bytes: Limit) -> Result<Option<Document>, coqui_aos::Error> {
    let bound = head_bytes
        .get()
        .map_or(coqui_aos::Limit::UNBOUNDED, coqui_aos::Limit::at);
    let read = read_front_matter(bytes, &Settings::default().manifest_bytes(bound));
    use coqui_aos::Case;
    match (read.case, read.error) {
        (Case::None | Case::Malformed | Case::Unterminated, _) => Ok(None),
        (_, Some(error)) => Err(error),
        (_, None) => Ok(read.data),
    }
}

/// The front matter keys AI6 reads, each as its type or, when the file gives another, as absent
/// (AOS hands the front matter over as an untyped map).
#[derive(Default, Deserialize)]
#[serde(default)]
struct SkillFront {
    #[serde(deserialize_with = "as_given")]
    name: Option<String>,
    #[serde(deserialize_with = "as_given")]
    description: Option<String>,
    #[serde(rename = "argument-hint", deserialize_with = "as_given")]
    argument_hint: Option<String>,
    #[serde(rename = "user-invocable", deserialize_with = "as_given")]
    user_invocable: Option<bool>,
}

impl SkillFront {
    fn of(front_matter: &Document) -> Self {
        Self::deserialize(front_matter).unwrap_or_default()
    }
}

/// A value of type `T`, or `None` for one of another type.
fn as_given<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    Ok(T::deserialize(deserializer).ok())
}

/// The `SKILL.md` front matter keys that grant nothing and run nothing
/// (code.claude.com/docs/en/skills): any other key, such as `allowed-tools`, `hooks`,
/// `shell`, `model` or `context`, or one Claude Code adds later, needs tools allowed.
pub const SKILL_INERT_KEYS: [&str; 12] = [
    "name",
    "description",
    "when_to_use",
    "argument-hint",
    "arguments",
    "disable-model-invocation",
    "user-invocable",
    "disallowed-tools",
    "paths",
    "metadata",
    "license",
    "compatibility",
];

/// Checks the skill in `dir` as `name`: a `SKILL.md` that is a regular file of at most
/// `file_bytes`, UTF-8, opening with `---` front matter that parses as YAML with `name` equal
/// to `name` and a non-empty `description`. Unless `allow_tools`, its front matter has only
/// [`SKILL_INERT_KEYS`] and it has no injected command (`` !`command` ``, or a fenced block
/// opened with `` ```! ``), since those grant tools or run commands in the Run; a refusal
/// names `tools_setting` as what would let it load. Reads the file; never follows a link.
///
/// # Errors
///
/// A message saying what is wrong with it.
pub fn check_skill(
    dir: &Path,
    name: &str,
    allow_tools: bool,
    tools_setting: &str,
    file_bytes: Limit,
) -> Result<(), String> {
    let path = dir.join("SKILL.md");
    let metadata = std::fs::symlink_metadata(dir)
        .and_then(|metadata| {
            if metadata.is_dir() {
                std::fs::symlink_metadata(&path)
            } else {
                Err(std::io::Error::other(
                    "the skill is not a directory (a link is never followed)",
                ))
            }
        })
        .map_err(|error| format!("{}: {error}", path.display()))?;
    if !metadata.file_type().is_file() || !file_bytes.allows(metadata.len()) {
        return Err(format!(
            "{} is not a regular file of at most {file_bytes} bytes",
            path.display()
        ));
    }
    let bytes = std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let text =
        std::str::from_utf8(&bytes).map_err(|error| format!("{}: {error}", path.display()))?;
    let keys = front_matter(&bytes, file_bytes)
        .map_err(|error| format!("SKILL.md front matter is not a YAML mapping: {error}"))?
        .ok_or("SKILL.md does not open with front matter between two `---` lines")?;
    let read = SkillFront::of(&keys);
    if read.name.as_deref() != Some(name) {
        return Err(format!("SKILL.md front matter does not have name: {name}"));
    }
    if read
        .description
        .as_deref()
        .unwrap_or_default()
        .trim()
        .is_empty()
    {
        return Err("SKILL.md front matter has no description".to_owned());
    }
    if allow_tools {
        return Ok(());
    }
    if let Some(key) = keys
        .keys()
        .find(|key| !SKILL_INERT_KEYS.contains(&key.as_str()))
    {
        return Err(format!(
            "SKILL.md front matter sets {key:?}, which can grant tools, run commands or change \
             the Run; only {tools_setting} = true lets it load"
        ));
    }
    if injects_commands(text) {
        return Err(format!(
            "SKILL.md injects a command (!`…` or a ```! block), which runs before the Agent \
             reads it; only {tools_setting} = true lets it load"
        ));
    }
    Ok(())
}

/// What the `SKILL.md` in `dir` says it is for: its front matter's `description`.
pub fn skill_description(dir: &Path) -> Option<String> {
    let bytes = std::fs::read(dir.join("SKILL.md")).ok()?;
    let keys = front_matter(&bytes, Limit::UNBOUNDED).ok()??;
    SkillFront::of(&keys).description
}

/// What a skill's `SKILL.md` front matter says to a person choosing it from a menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillSummary {
    /// The front matter's `description`.
    pub description: String,
    /// Its `argument-hint`, such as `[issue-number]`.
    pub argument_hint: Option<String>,
    /// False when it sets `user-invocable: false`: only the model may call it, so no menu
    /// offers it.
    pub user_invocable: bool,
}

/// The menu summary of the skill whose `SKILL.md` is in `dir`; `None` when the file cannot be
/// read or has no `description`.
pub fn skill_summary(dir: &Path) -> Option<SkillSummary> {
    let bytes = std::fs::read(dir.join("SKILL.md")).ok()?;
    let keys = front_matter(&bytes, Limit::UNBOUNDED).ok()??;
    let read = SkillFront::of(&keys);
    Some(SkillSummary {
        description: read.description?,
        argument_hint: read.argument_hint,
        user_invocable: read.user_invocable.unwrap_or(true),
    })
}

/// Whether `text` holds a command Claude Code runs when the skill loads: `!` then a backtick
/// anywhere (Claude Code runs it only at a line start or after whitespace; any is refused), or
/// a fence of three or more backticks or tildes followed by `!`.
fn injects_commands(text: &str) -> bool {
    text.contains("!`")
        || text.lines().any(|line| {
            let line = line.trim_start();
            ['`', '~'].iter().any(|fence| {
                let after = line.trim_start_matches(*fence);
                line.len() - after.len() >= 3 && after.trim_start().starts_with('!')
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every front matter shape the readers meet, with what each says of it.
    #[test]
    fn the_front_matter_readers_are_fixed_text() {
        let cases = [
            "---\nname: probe\ndescription: Does a thing.\nargument-hint: \"[issue]\"\nuser-invocable: false\n---\nbody\n",
            "---\nname: probe\ndescription: Does a thing.\n---\n",
            "---\nname: probe\ndescription: 7\nargument-hint: 8\n---\n",
            "---\nname: probe\ndescription: \"   \"\n---\n",
            "---\nname: 9\ndescription: Does a thing.\nuser-invocable: \"no\"\n---\n",
            "---\nname: probe\ndescription: Does a thing.\nuser-invocable: 0\nargument-hint: [a, b]\n---\n",
            "---\nname: probe\ndescription: Does a thing.\nmodel: opus\n---\n",
            "---\nname: other\ndescription: Does a thing.\n---\n",
            "---\n- not\n- a mapping\n---\n",
            "no front matter\n",
        ];
        let mut text = String::new();
        for (index, case) in cases.iter().enumerate() {
            let root = tempfile::tempdir().unwrap();
            let dir = root.path().join("probe");
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(dir.join("SKILL.md"), case).unwrap();
            text.push_str(&format!(
                "== {index}\ncheck {:?}\nallowed {:?}\ndescription {:?}\nsummary {:?}\n",
                check_skill(&dir, "probe", false, "setting", Limit::UNBOUNDED)
                    .map_err(|error| error.replace(&dir.display().to_string(), "<dir>")),
                check_skill(&dir, "probe", true, "setting", Limit::UNBOUNDED)
                    .map_err(|error| error.replace(&dir.display().to_string(), "<dir>")),
                skill_description(&dir),
                skill_summary(&dir),
            ));
        }
        crate::golden::check("skills_front_matter.txt", &text);
    }
}
