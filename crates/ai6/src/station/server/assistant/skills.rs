//! Moneypenny's skills on a Station: the skills a job gives her, installed in her working
//! directory before her harness starts.
//!
//! Each entry of the roster's catalog is `overlay/skill`. The overlay is fetched and verified
//! against its `[overlay.<name>]` pin by the overlay store, as a Run's overlays are; only
//! `skills/<skill>/` of it is copied, never through a link, into `.claude/skills/<skill>/`, and
//! the copy's `SKILL.md` is checked as every delivered skill is ([`check_skill`]). Nothing else
//! of the overlay (`bin/`, `lib/`, rules, environment) reaches her. A skill that fails is left
//! out: the Station's log says why and its logbook gets a `provider` finding, and the
//! conversation is told. `.claude/` is a plugin of the harness named [`SKILLS_PLUGIN`], which
//! Claude Code loads with `--plugin-dir` even under `--restricted`; she cannot write there (no
//! path with a name starting with `.`).

use crate::station::limits::HarnessLimits;
use std::fs;
use std::path::{Path, PathBuf};

use crate::directorates::m::assistant::{AssistantSettings, SKILLS_PLUGIN, skill_ref};
use crate::directorates::q::overlays::OverlayRecord;
use crate::directorates::q::overlays::check_skill;
use crate::directorates::registry::logbook::{
    Severity, StationFinding, StationFindingKind, StationReport,
};

use super::workspace::is_link;
use super::{DaemonState, Logger};
use crate::station::overlays::fetch_root;
use std::collections::BTreeMap;

/// The directory of her working directory the skills are installed in: the plugin's root.
pub(super) const SKILLS_ROOT: &str = ".claude";

/// What [`install`] put in place.
#[derive(Debug, Default)]
pub(super) struct Installed {
    /// The skills installed, in the order asked.
    pub(super) names: Vec<String>,
    /// The plugin directory, when one skill or more is installed.
    pub(super) dir: Option<PathBuf>,
    /// What the conversation should be told: each skill left out.
    pub(super) notices: Vec<String>,
}

/// Installs each of `wanted`, all entries of `settings`' catalog, in `area`; a skill that cannot
/// be installed as its overlay's pin holds it is left out, logged through `log` and filed in the Station's
/// logbook. Blocks on the filesystem and the Registry.
///
/// # Errors
///
/// A message when `area`'s plugin directory cannot be made at all.
pub(super) fn install(
    state: &DaemonState,
    log: &Logger,
    area: &Path,
    settings: &AssistantSettings,
    wanted: &[String],
) -> Result<Installed, String> {
    let mut installed = Installed::default();
    if wanted.is_empty() {
        return Ok(installed);
    }
    let root = area.join(SKILLS_ROOT);
    match fs::symlink_metadata(&root) {
        Ok(_) => fs::remove_dir_all(&root)
            .map_err(|error| format!("{} not cleared: {error}", root.display()))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("{}: {error}", root.display())),
    }
    let limits = &state.station.limits().harness;
    let mut roots: BTreeMap<String, Result<PathBuf, String>> = BTreeMap::new();
    for entry in wanted {
        let Some((overlay, name)) = skill_ref(entry) else {
            continue;
        };
        if !settings.skills().contains(entry) {
            continue;
        }
        let identity = coqui_aos::normalize_name(overlay);
        let overlay_root = roots
            .entry(identity.clone())
            .or_insert_with(|| overlay_root(state, &identity))
            .clone();
        let target = root.join("skills").join(name);
        let outcome = overlay_root
            .map_err(Skipped::Other)
            .and_then(|overlay_root| {
                copy_tree(&overlay_root.join("skills").join(name), &target, limits)
            })
            .and_then(|()| {
                check_skill(
                    &target,
                    name,
                    settings.skills_allow_tools(),
                    "assistant.skills_allow_tools",
                    limits.manifest_file_bytes,
                )
                .map_err(Skipped::Other)
            });
        match outcome {
            Ok(()) => installed.names.push(name.to_owned()),
            Err(Skipped::Other(reason)) => {
                let _ = fs::remove_dir_all(&target);
                let line = format!("assistant skill {entry} was not installed: {reason}");
                log(&line);
                file_finding(state, entry, &line);
                installed.notices.push(format!(
                    "The skill {entry:?} is not available in this conversation: the Station \
                     could not install it as its overlay's pin holds it."
                ));
            }
        }
    }
    if !installed.names.is_empty() {
        let dir = root.join(".claude-plugin");
        fs::create_dir_all(&dir)
            .and_then(|()| fs::write(dir.join("plugin.json"), plugin_manifest()))
            .map_err(|error| format!("the skills' plugin manifest was not written: {error}"))?;
        installed.dir = Some(root);
    }
    Ok(installed)
}

/// The `plugin.json` that makes the installed skills a plugin of the harness.
fn plugin_manifest() -> String {
    #[derive(serde::Serialize)]
    struct Manifest {
        name: &'static str,
        description: &'static str,
    }
    let manifest = Manifest {
        name: SKILLS_PLUGIN,
        description: "Moneypenny's skills from the AI6 roster's catalog",
    };
    serde_json::to_string(&manifest).unwrap_or_default()
}

/// Why a skill was left out.
enum Skipped {
    /// Its overlay could not be fetched or verified, the skill could not be copied or read, or
    /// its `SKILL.md` was refused.
    Other(String),
}

/// The stored, verified directory of the overlay `identity`, or why it cannot be had.
fn overlay_root(state: &DaemonState, identity: &str) -> Result<PathBuf, String> {
    let catalog =
        state.station.credentials.catalog().ok_or_else(|| {
            "this Station has no loadout document, so no overlay records".to_owned()
        })?;
    let record: &OverlayRecord = catalog
        .overlays()
        .get(identity)
        .ok_or_else(|| format!("this Station has no [overlay.{identity}]"))?;
    let state_dir = state
        .station
        .state_dir()
        .map_err(|error| error.to_string())?;
    let secret = |name: &str| super::super::credentials::read_for_overlay(state, name);
    fetch_root(
        identity,
        record,
        &state.station.limits().overlays,
        &state_dir,
        state.station.overlay_base.as_deref(),
        &secret,
    )
}

impl From<String> for Skipped {
    fn from(reason: String) -> Self {
        Self::Other(reason)
    }
}

/// Files a `provider` finding on this Station's logbook; a Registry that refuses it is only
/// logged.
fn file_finding(state: &DaemonState, name: &str, line: &str) {
    let report = StationReport::new(
        state.station_id.clone(),
        format!("Moneypenny's skill {name} was not installed."),
        state.clock.now(),
    )
    .with_findings([StationFinding::new(
        StationFindingKind::Provider,
        Severity::Warning,
        line,
    )]);
    if let Err(error) = state.intake.file_station_report(&report) {
        eprintln!("ai6: the finding on skill {name} was not filed: {error}");
    }
}

/// Copies the directory `from` to `to` (which must not exist), refusing a link, a device or a
/// pipe anywhere in it, and the limits a [`ProjectManifest`] keeps.
fn copy_tree(from: &Path, to: &Path, limits: &HarnessLimits) -> Result<(), Skipped> {
    let metadata = fs::symlink_metadata(from).map_err(|error| error.to_string())?;
    if is_link(&metadata) || !metadata.is_dir() {
        return Err(Skipped::Other(format!(
            "{} is not a directory (a link is never followed)",
            from.display()
        )));
    }
    let mut copied = (0usize, 0u64);
    copy_dir(from, to, &mut copied, limits).map_err(Skipped::Other)
}

fn copy_dir(
    from: &Path,
    to: &Path,
    copied: &mut (usize, u64),
    limits: &HarnessLimits,
) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|error| format!("{}: {error}", to.display()))?;
    let mut entries: Vec<_> = fs::read_dir(from)
        .map_err(|error| format!("{}: {error}", from.display()))?
        .collect::<Result<_, _>>()
        .map_err(|error| format!("{}: {error}", from.display()))?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        let target = to.join(entry.file_name());
        let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
        if is_link(&metadata) {
            return Err(format!(
                "{} is a link, which is never followed",
                path.display()
            ));
        }
        if metadata.is_dir() {
            copy_dir(&path, &target, copied, limits)?;
            continue;
        }
        if !metadata.file_type().is_file() {
            return Err(format!("{} is not a regular file", path.display()));
        }
        copied.0 += 1;
        copied.1 += metadata.len();
        if !limits.manifest_file_bytes.allows(metadata.len())
            || !limits.manifest_files.allows(copied.0)
            || !limits.manifest_bytes.allows(copied.1)
        {
            return Err(format!(
                "the skill passes {} bytes a file, {} files or {} bytes",
                limits.manifest_file_bytes, limits.manifest_files, limits.manifest_bytes
            ));
        }
        fs::copy(&path, &target).map_err(|error| format!("{}: {error}", path.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_plugin_manifest_keeps_its_recorded_form() {
        assert_eq!(
            super::plugin_manifest(),
            r#"{"name":"ai6","description":"Moneypenny's skills from the AI6 roster's catalog"}"#
        );
    }
}
