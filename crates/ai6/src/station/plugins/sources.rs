//! Providers written in other languages: guatiao sources and the script libraries they serve,
//! checked like native libraries.
//!
//! A *source file* is a native library that declares `source=<type>` (`python`, `js`, `lua`,
//! `rhai`, `wasm`, `remote`): it is code the Station runs, so it is pinned by the digest of its
//! bytes, signed by a publisher, copied and refused exactly as a provider library is. A *script
//! library* is a manifest (`NAME.guatiao`, TOML) and the files under its `paths`: it is pinned,
//! keyed by the manifest's file name, by the digest of one byte string made from the manifest and
//! those files ([`bundle_bytes`]), and under `strict` it is served from a copy under that digest.

use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::io::Write as _;
use std::path::{Component, Path, PathBuf};

use guatiao::library::Registry;
use guatiao::{Map, ToValue as _, Value};
use sha2::Digest as _;

use super::{
    FoundLibrary, LibraryCheck, PeerId, PinCheck, PluginPolicy, PluginProfile, PluginScanSummary,
    hold_copy, is_ai6_kind, library_pin, verify_ed25519,
};

/// The extension a verified copy of a script library's directory carries.
pub(super) const SCRIPT_COPY: &str = "script";

/// The file inside a verified script copy that a process holds a shared lock on while it serves
/// from the copy. It is not part of the bundle.
const HELD: &str = ".held";

/// Directory names a bundle leaves out: what an interpreter writes next to the code it ran.
const GENERATED: [&str; 1] = ["__pycache__"];

/// Whether `name` is a manifest's file name: `X.guatiao`, `X.guatiao.N` or `X.guatiao.N.M`.
pub(super) fn is_manifest_name(name: &str) -> bool {
    let parts: Vec<&str> = name.split('.').collect();
    let number = |part: &&str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    let at = if parts.len() >= 2 && parts[parts.len() - 1] == "guatiao" {
        parts.len() - 1
    } else if parts.len() >= 3
        && parts[parts.len() - 2] == "guatiao"
        && number(&parts[parts.len() - 1])
    {
        parts.len() - 2
    } else if parts.len() >= 4
        && parts[parts.len() - 3] == "guatiao"
        && number(&parts[parts.len() - 2])
        && number(&parts[parts.len() - 1])
    {
        parts.len() - 3
    } else {
        return false;
    };
    at > 0 && !parts[..at].join(".").is_empty()
}

/// A manifest, read without running anything.
#[derive(Debug, Clone)]
pub(super) struct Script {
    /// The manifest where it was found.
    pub manifest: PathBuf,
    /// Its file name, which a pin-set entry and a signature name.
    pub file: String,
    /// The `type` it names: the source that serves it.
    pub serves: String,
    /// The kinds its providers serve.
    pub kinds: Vec<String>,
    /// Where its code is, relative to the manifest.
    pub paths: Vec<String>,
}

/// Reads the manifest at `path`: TOML, with or without a `#!toml` first line.
pub(super) fn read_manifest(path: &Path) -> Result<Script, String> {
    let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    let body = match text.split_once('\n') {
        Some((first, rest)) if first.trim() == "#!toml" => rest,
        Some((first, _)) if first.starts_with("#!") => {
            return Err(format!(
                "a manifest in `{}` cannot be pinned: only TOML manifests are read",
                first.trim_start_matches("#!").trim()
            ));
        }
        _ => text.as_str(),
    };
    let table: toml::Table = toml::from_str(body).map_err(|error| error.to_string())?;
    let text_list = |key: &str| -> Result<Option<Vec<String>>, String> {
        match table.get(key) {
            None => Ok(None),
            Some(toml::Value::Array(items)) => items
                .iter()
                .map(|item| {
                    item.as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| format!("`{key}` holds something that is not text"))
                })
                .collect::<Result<Vec<_>, _>>()
                .map(Some),
            Some(_) => Err(format!("`{key}` is not a list of text")),
        }
    };
    let serves = table
        .get("type")
        .and_then(toml::Value::as_str)
        .ok_or("`type` is missing or not text")?
        .to_owned();
    Ok(Script {
        manifest: path.to_path_buf(),
        file: path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .ok_or("no file name")?,
        serves,
        kinds: text_list("kinds")?.unwrap_or_default(),
        paths: text_list("paths")?.unwrap_or_else(|| vec![".".to_owned()]),
    })
}

/// Every file a manifest's library is made of, by its name relative to the manifest's directory
/// with `/` as the separator: the manifest, and every file under each of its `paths`.
///
/// # Errors
///
/// A `paths` entry that leaves the manifest's directory, a symbolic link, or a file that cannot
/// be read: a library that cannot be told from another by its bytes is not pinned.
pub(super) fn bundle_files(script: &Script) -> Result<BTreeMap<String, PathBuf>, String> {
    let root = script.manifest.parent().unwrap_or(Path::new("."));
    let mut files = BTreeMap::new();
    files.insert(script.file.clone(), script.manifest.clone());
    for entry in &script.paths {
        let relative = Path::new(entry);
        if relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
        {
            return Err(format!(
                "its `paths` entry `{entry}` leaves the manifest's directory"
            ));
        }
        collect(
            root,
            &root.join(relative),
            &mut files,
            &format!("{}.sig", script.file),
        )?;
    }
    Ok(files)
}

fn collect(
    root: &Path,
    at: &Path,
    files: &mut BTreeMap<String, PathBuf>,
    signature: &str,
) -> Result<(), String> {
    let meta =
        std::fs::symlink_metadata(at).map_err(|error| format!("{}: {error}", at.display()))?;
    if meta.file_type().is_symlink() {
        return Err(format!("{} is a symbolic link", at.display()));
    }
    if meta.is_dir() {
        let mut names: Vec<PathBuf> = std::fs::read_dir(at)
            .map_err(|error| format!("{}: {error}", at.display()))?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .collect();
        names.sort();
        for path in names {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
            if path.is_dir() && name.as_deref().is_some_and(|n| GENERATED.contains(&n)) {
                continue;
            }
            if at == root && name.as_deref().is_some_and(|n| n == HELD || n == signature) {
                continue;
            }
            collect(root, &path, files, signature)?;
        }
    } else if meta.is_file() {
        let relative = at
            .strip_prefix(root)
            .map_err(|_| format!("{} is outside the manifest's directory", at.display()))?;
        let name = relative
            .components()
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        files.insert(name, at.to_path_buf());
    }
    Ok(())
}

/// The one byte string a script library is pinned by: for each file in name order, the name's
/// length (8 bytes, big endian), the name, the content's length (8 bytes) and the content.
///
/// # Errors
///
/// A file that cannot be read.
pub(super) fn bundle_bytes(files: &BTreeMap<String, PathBuf>) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    for (name, path) in files {
        let content = std::fs::read(path)?;
        bytes.extend_from_slice(&(name.len() as u64).to_be_bytes());
        bytes.extend_from_slice(name.as_bytes());
        bytes.extend_from_slice(&(content.len() as u64).to_be_bytes());
        bytes.extend_from_slice(&content);
    }
    Ok(bytes)
}

/// The digest `script`'s library has now, read from `manifest`'s directory.
pub(super) fn bundle_digest(manifest: &Path) -> Result<PeerId, String> {
    let script = read_manifest(manifest)?;
    let bytes = bundle_bytes(&bundle_files(&script)?).map_err(|error| error.to_string())?;
    Ok(library_pin(&bytes))
}

/// The bytes of whatever is at `path` that a pin names: a library or source file's own, or a
/// manifest's bundle.
pub(super) fn pinned_bytes(path: &Path) -> std::io::Result<Vec<u8>> {
    let is_manifest = path
        .file_name()
        .is_some_and(|name| is_manifest_name(&name.to_string_lossy()));
    if !is_manifest {
        return std::fs::read(path);
    }
    let other = |message: String| std::io::Error::new(std::io::ErrorKind::InvalidInput, message);
    let script = read_manifest(path).map_err(other)?;
    bundle_bytes(&bundle_files(&script).map_err(other)?)
}

/// The manifests on `paths`: in each directory entry and its immediate subdirectories, and each
/// file entry that is one. Name order.
pub(super) fn manifests(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let named = |path: &Path| {
        path.is_file()
            && path
                .file_name()
                .is_some_and(|name| is_manifest_name(&name.to_string_lossy()))
    };
    for entry in paths {
        if entry.is_dir() {
            let Ok(listing) = std::fs::read_dir(entry) else {
                continue;
            };
            for item in listing.filter_map(Result::ok).map(|item| item.path()) {
                if named(&item) {
                    found.push(item);
                } else if item.is_dir()
                    && let Ok(inner) = std::fs::read_dir(&item)
                {
                    found.extend(
                        inner
                            .filter_map(Result::ok)
                            .map(|item| item.path())
                            .filter(|path| named(path)),
                    );
                }
            }
        } else if named(entry) {
            found.push(entry.clone());
        }
    }
    found.sort();
    found.dedup();
    found
}

/// A script library `scan` accepted, ready to be served.
#[derive(Debug, Clone)]
pub(super) struct Accepted {
    /// The manifest the source reads: the verified copy's under `strict`.
    pub manifest: PathBuf,
    /// What the operator knows it as.
    pub shown: String,
    /// The `type` it names.
    pub serves: String,
}

/// A source file `scan` accepted.
#[derive(Debug, Clone)]
pub(super) struct AcceptedSource {
    /// The file to map: the verified copy's under `strict`.
    pub path: PathBuf,
    /// What the operator knows it as.
    pub shown: String,
    /// The `source=` it declares.
    pub serves: String,
}

/// The type a source file serves, or `None` when `path` is not one.
pub(super) fn source_of(path: &Path) -> Option<String> {
    let probed = guatiao::library::probe(path).ok()?;
    probed.declared.values("source").next().map(str::to_owned)
}

/// Checks each manifest on `paths` against `policy`, as a provider library is checked, and
/// returns the ones to serve. Under `strict` an accepted library is copied into the verified
/// directory (when `copy`) and served from the copy; `found_at` records copy to original for the
/// clearing of old copies.
pub(super) fn check_scripts(
    paths: &[PathBuf],
    policy: &PluginPolicy,
    copy: bool,
    summary: &mut PluginScanSummary,
    found_at: &mut BTreeMap<PathBuf, PathBuf>,
    holds: &mut Vec<File>,
) -> Vec<Accepted> {
    let mut accepted = Vec::new();
    for manifest in manifests(paths) {
        let shown = manifest.display().to_string();
        let script = match read_manifest(&manifest) {
            Ok(script) => script,
            Err(why) => {
                summary.skipped.push(format!("{shown}: {why}"));
                continue;
            }
        };
        if !script.kinds.iter().any(|kind| is_ai6_kind(kind)) {
            summary.skipped.push(format!(
                "{shown}: it declares no supported AI6 provider kind"
            ));
            continue;
        }
        let gathered = bundle_files(&script).and_then(|files| {
            bundle_bytes(&files)
                .map(|bytes| (files, bytes))
                .map_err(|error| format!("{}: {error}", manifest.display()))
        });
        let (files, bytes) = match gathered {
            Ok(gathered) => gathered,
            Err(why) if policy.profile == PluginProfile::Strict => {
                summary
                    .refused
                    .push(format!("{shown}: cannot be pinned: {why}"));
                continue;
            }
            Err(why) => {
                // Not strict: it loads from where it is, and the pin cannot be checked.
                summary.weakened.push(format!(
                    "script library {} cannot be pinned ({why}) and loads because the plugin profile is {}",
                    script.file,
                    policy.profile.as_str()
                ));
                accepted.push(Accepted {
                    manifest: manifest.clone(),
                    shown,
                    serves: script.serves,
                });
                continue;
            }
        };
        let sha256: [u8; 32] = sha2::Sha256::digest(&bytes).into();
        let digest = PeerId::from_bytes(sha256);
        let signature = std::fs::read(manifest.with_file_name(format!("{}.sig", script.file))).ok();
        let check = policy.pins.check_digested(
            &script.file,
            &bytes,
            &sha256,
            signature.as_deref(),
            &verify_ed25519,
        );
        let verdict = match &check {
            PinCheck::Accepted(held) => format!("accepted: {held}"),
            PinCheck::Unpinned => "unpinned".to_owned(),
            PinCheck::Refused(why) => format!("refused: {why}"),
        };
        summary.checked.push(LibraryCheck {
            path: shown.clone(),
            digest: digest.to_string(),
            verdict: verdict.clone(),
            loaded_from: None,
        });
        match (policy.profile, check) {
            (PluginProfile::Strict, PinCheck::Accepted(_)) => {
                if !copy {
                    continue;
                }
                let Some(directory) = &policy.verified_dir else {
                    summary
                        .refused
                        .push(format!("{shown}: no directory for verified copies"));
                    continue;
                };
                match copy_bundle(directory, &digest, &files, &script) {
                    Ok((dir, held)) => {
                        let served = dir.join(&script.file);
                        if let Some(check) = summary.checked.last_mut() {
                            check.loaded_from = Some(dir.display().to_string());
                        }
                        found_at.insert(dir, manifest.clone());
                        holds.extend(held);
                        accepted.push(Accepted {
                            manifest: served,
                            shown,
                            serves: script.serves,
                        });
                    }
                    Err(error) => summary.failed.push(format!(
                        "{shown}: the verified copy was not written: {error}"
                    )),
                }
            }
            (PluginProfile::Strict, PinCheck::Unpinned) => {
                summary.refused.push(format!(
                    "{shown}: {} is not pinned ({digest}); `ai6 plugins pin` prints its entry",
                    script.file
                ));
                found_script(
                    summary,
                    &script,
                    &digest,
                    "unpinned",
                    signature.as_deref(),
                    &sha256,
                    policy,
                );
            }
            (PluginProfile::Strict, PinCheck::Refused(why)) => {
                summary.refused.push(format!("{shown}: {why}"));
                found_script(
                    summary,
                    &script,
                    &digest,
                    &format!("refused: {why}"),
                    signature.as_deref(),
                    &sha256,
                    policy,
                );
            }
            (_, PinCheck::Unpinned) => {
                summary.weakened.push(format!(
                    "library {} is not pinned ({digest}) and loads because the plugin profile is {}",
                    script.file,
                    policy.profile.as_str()
                ));
                accepted.push(Accepted {
                    manifest,
                    shown,
                    serves: script.serves,
                });
            }
            (_, PinCheck::Refused(why)) => {
                summary.weakened.push(format!(
                    "library {} is not accepted by its pin ({why}) and loads because the plugin profile is {}",
                    script.file,
                    policy.profile.as_str()
                ));
                accepted.push(Accepted {
                    manifest,
                    shown,
                    serves: script.serves,
                });
            }
            _ => accepted.push(Accepted {
                manifest,
                shown,
                serves: script.serves,
            }),
        }
    }
    accepted
}

fn found_script(
    summary: &mut PluginScanSummary,
    script: &Script,
    digest: &PeerId,
    verdict: &str,
    signature: Option<&[u8]>,
    sha256: &[u8; 32],
    policy: &PluginPolicy,
) {
    let digest = digest.to_string();
    if summary
        .found
        .iter()
        .any(|held| held.file == script.file && held.digest == digest)
    {
        return;
    }
    summary.found.push(FoundLibrary {
        file: script.file.clone(),
        digest,
        kinds: script.kinds.clone(),
        declared: vec![format!("type={}", script.serves)],
        verdict: verdict.to_owned(),
        signed: signature.is_some(),
        publisher: signature
            .and_then(|signature| {
                policy
                    .pins
                    .publisher_of(&script.file, sha256, signature, &verify_ed25519)
            })
            .map(|key| key.to_string()),
    });
}

/// Writes the bundle into `directory` as `sha256-HEX.script/`, unless a copy of that name already
/// holds the digest, and returns it with a shared lock held on it. On Unix the copy is read-only.
fn copy_bundle(
    directory: &Path,
    digest: &PeerId,
    files: &BTreeMap<String, PathBuf>,
    script: &Script,
) -> std::io::Result<(PathBuf, Option<File>)> {
    std::fs::create_dir_all(directory)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))?;
    }
    let target = directory.join(format!("sha256-{}.{SCRIPT_COPY}", digest.hex()));
    let whole = |at: &Path| bundle_digest(&at.join(&script.file)).is_ok_and(|held| held == *digest);
    if target.is_dir() && whole(&target) {
        return Ok((target.clone(), hold_copy(&target.join(HELD))));
    }
    let partial = directory.join(format!(
        ".partial-{}-{}",
        std::process::id(),
        digest.hex().get(..12).unwrap_or("copy")
    ));
    if partial.exists() {
        make_writable(&partial)?;
        std::fs::remove_dir_all(&partial)?;
    }
    std::fs::create_dir_all(&partial)?;
    for (name, from) in files {
        let to = partial.join(name);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut copy = File::create(&to)?;
        copy.write_all(&std::fs::read(from)?)?;
        copy.sync_all()?;
    }
    File::create(partial.join(HELD))?;
    if !whole(&partial) {
        make_writable(&partial)?;
        std::fs::remove_dir_all(&partial)?;
        return Err(std::io::Error::other("changed after it was verified"));
    }
    if target.exists() {
        make_writable(&target)?;
        std::fs::remove_dir_all(&target)?;
    }
    std::fs::rename(&partial, &target)?;
    make_read_only(&target)?;
    if !whole(&target) {
        return Err(std::io::Error::other("changed after it was verified"));
    }
    Ok((target.clone(), hold_copy(&target.join(HELD))))
}

#[cfg(unix)]
fn walk_permissions(path: &Path, dir: u32, file: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if path.is_dir() {
        // The directory must stay writable while its entries change.
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
        for entry in std::fs::read_dir(path)? {
            walk_permissions(&entry?.path(), dir, file)?;
        }
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(dir))
    } else {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(file))
    }
}

/// Makes `path` and everything under it writable, so it can be removed.
pub(super) fn make_writable(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        walk_permissions(path, 0o700, 0o600)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

fn make_read_only(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        walk_permissions(path, 0o500, 0o400)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

/// Adds each accepted source file to `registry` with the manifests of the type it serves and
/// `kinds` (the kind descriptions a provider written in a script is built against), refreshes,
/// and reports what loaded and what did not in `summary`.
pub(super) fn serve(
    registry: &mut Registry,
    sources: &[AcceptedSource],
    scripts: &[Accepted],
    settings: &BTreeMap<String, Map>,
    kinds: &Path,
    summary: &mut PluginScanSummary,
) {
    for script in scripts {
        if !sources.iter().any(|source| source.serves == script.serves) {
            summary.failed.push(format!(
                "{}: no source file for type `{}` is on the plugin paths",
                script.shown, script.serves
            ));
        }
    }
    let mut added = false;
    for source in sources {
        let manifests: Vec<Value> = scripts
            .iter()
            .filter(|script| script.serves == source.serves)
            .filter_map(|script| script.manifest.to_str())
            .map(|path| Value::from(path.to_owned()))
            .collect();
        if manifests.is_empty() {
            continue;
        }
        let mut config = settings
            .get(&source.serves)
            .cloned()
            .unwrap_or_else(Map::new);
        let list = |items: Vec<Value>| VecDeque::from(items).to_value();
        let configured = list(manifests).and_then(|manifests| {
            config.set("manifests", manifests);
            list(vec![Value::from(kinds.display().to_string())]).map(|kinds| {
                config.set("kinds", kinds);
            })
        });
        if let Err(error) = configured {
            summary.failed.push(format!("{}: {error}", source.shown));
            continue;
        }
        match registry.add_source_file(&source.path, &config) {
            Ok(_) => added = true,
            Err(error) => summary.failed.push(format!("{}: {error}", source.shown)),
        }
    }
    if !added {
        return;
    }
    let refreshed = registry.refresh();
    let shown = |name: &str, id: &str| format!("{id} (a {name} library)");
    for served in &refreshed.loaded {
        summary.loaded.push(shown(
            sources
                .iter()
                .find(|source| source.path.display().to_string() == served.source)
                .map_or(served.source.as_str(), |source| source.shown.as_str()),
            &served.id,
        ));
    }
    for (source, id, why) in &refreshed.skipped {
        summary.skipped.push(format!("{id} via {source}: {why:?}"));
    }
    for refused in &refreshed.refused {
        summary.failed.push(format!(
            "{}: {}",
            refused.id.as_deref().unwrap_or(&refused.source),
            refused.reason
        ));
    }
    for (source, note) in &refreshed.notes {
        summary
            .notes
            .push(format!("{source}: {}: {}", note.subject(), note.text()));
    }
}

/// The manifests on `paths` with no check, as the `off` profile takes them.
pub(super) fn unchecked(paths: &[PathBuf], summary: &mut PluginScanSummary) -> Vec<Accepted> {
    let mut accepted = Vec::new();
    for manifest in manifests(paths) {
        let shown = manifest.display().to_string();
        match read_manifest(&manifest) {
            Ok(script) if script.kinds.iter().any(|kind| is_ai6_kind(kind)) => {
                accepted.push(Accepted {
                    manifest,
                    shown,
                    serves: script.serves,
                });
            }
            Ok(_) => summary.skipped.push(format!(
                "{shown}: it declares no supported AI6 provider kind"
            )),
            Err(why) => summary.skipped.push(format!("{shown}: {why}")),
        }
    }
    accepted
}

/// Writes the kind descriptions a script is built against into a private directory, which must
/// stay while the sources may read it.
pub(super) fn describe_kinds(
    summary: &mut PluginScanSummary,
) -> Option<(tempfile::TempDir, PathBuf)> {
    let written = tempfile::tempdir().and_then(|dir| {
        let file = dir.path().join("ai6.kinds.json");
        std::fs::write(&file, crate::kinds::json()).map(|()| (dir, file))
    });
    match written {
        Ok(kept) => Some(kept),
        Err(error) => {
            summary.failed.push(format!(
                "the kind descriptions for scripts were not written: {error}"
            ));
            None
        }
    }
}
