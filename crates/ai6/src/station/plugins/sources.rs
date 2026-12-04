//! Providers written in other languages: guatiao sources and the script libraries they serve,
//! checked like native libraries.
//!
//! A *source file* is a native library that declares `source=<type>` (`python`, `js`, `lua`,
//! `rhai`, `wasm`, `remote`): it is code the Station runs, so it is pinned by the digest of its
//! bytes, signed by a publisher, copied and refused exactly as a provider library is. A *script
//! library* is a manifest (`NAME.guatiao`, TOML) and the files under its `paths`: it is pinned,
//! keyed by the manifest's file name, by a SHA-256 over the manifest and those files
//! ([`bundle_sha256`]), and under `strict` it is served from a copy under that digest.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::File;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};

use guatiao::library::{Registry, SourceError};
use guatiao::{Map, ToValue as _, Value};
use sha2::Digest as _;

use super::{
    FoundLibrary, Held, LibraryCheck, PeerId, PinCheck, PluginPolicy, PluginProfile,
    PluginScanSummary, copy_verified_as, hold_copy, is_script_kind, library_pin, verify_ed25519,
};
use crate::wire::OpaqueJson;

/// The extension a verified copy of a script library's directory carries.
pub(super) const SCRIPT_COPY: &str = "script";

/// The file inside a verified script copy that a process holds a shared lock on while it serves
/// from the copy. It is not part of the bundle.
const HELD: &str = ".held";

/// The directory an interpreter writes bytecode into next to the code it ran: never part of a
/// library, since what it holds is code no pin covers.
const GENERATED: &str = "__pycache__";

/// One file of a bundle: where it is and the length the walk saw, which it is read to and no further.
#[derive(Debug, Clone)]
pub(super) struct Member {
    pub path: PathBuf,
    pub len: u64,
}

/// The files of a bundle by their name relative to the manifest's directory.
pub(super) type Files = BTreeMap<String, Member>;

/// What a script library may hold before it is read: a library over any of these is refused
/// without reading its files. The defaults are strict; raising one is reported as a weakening.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BundleLimits {
    /// The most bytes a manifest may have.
    pub manifest_bytes: u64,
    /// The most bytes the files of one library may have in all.
    pub total_bytes: u64,
    /// The most files and directories one library may have (guatiao's limit counts files).
    pub files: u32,
    /// The deepest directory under the manifest's, counting the manifest's as 0 (guatiao's own).
    pub depth: u32,
    /// The most `paths` entries one manifest may name.
    pub paths: u32,
}

impl Default for BundleLimits {
    fn default() -> Self {
        Self {
            manifest_bytes: 1 << 20,
            total_bytes: 512 << 20,
            files: 10_000,
            depth: 8,
            paths: 64,
        }
    }
}

impl BundleLimits {
    /// One line for each limit raised above its default.
    pub(super) fn weakenings(&self) -> Vec<String> {
        let default = Self::default();
        let mut lines = Vec::new();
        let mut raised = |name: &str, now: u64, was: u64| {
            if now > was {
                lines.push(format!(
                    "script library limit {name} is raised to {now} (default {was})"
                ));
            }
        };
        raised(
            "manifest_bytes",
            self.manifest_bytes,
            default.manifest_bytes,
        );
        raised("total_bytes", self.total_bytes, default.total_bytes);
        raised("files", self.files.into(), default.files.into());
        raised("depth", self.depth.into(), default.depth.into());
        raised("paths", self.paths.into(), default.paths.into());
        lines
    }
}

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
    /// Where its code is, relative to the manifest; `["."]` when it names none.
    pub paths: Vec<String>,
    /// The library's `module`, which a source joins onto each of `paths`.
    pub module: Option<String>,
    /// A JavaScript library's entry file, relative to the manifest.
    pub main: Option<String>,
    /// A `remote` library's server program and arguments, which the Station runs.
    pub child: Option<Vec<String>>,
    /// The limits it was read under, which its files are walked under.
    limits: BundleLimits,
}

/// Reads the manifest at `path`: TOML, with or without a `#!toml` first line.
pub(super) fn read_manifest(path: &Path, limits: &BundleLimits) -> Result<Script, String> {
    let meta = std::fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if meta.file_type().is_symlink() {
        return Err("the manifest is a symbolic link".to_owned());
    }
    if meta.len() > limits.manifest_bytes {
        return Err(format!(
            "the manifest has {} bytes, over the limit of {}",
            meta.len(),
            limits.manifest_bytes
        ));
    }
    // Read to the limit and one byte more, whatever the file turns out to be.
    let mut text = String::new();
    File::open(path)
        .and_then(|file| {
            file.take(limits.manifest_bytes + 1)
                .read_to_string(&mut text)
        })
        .map_err(|error| error.to_string())?;
    if text.len() as u64 > limits.manifest_bytes {
        return Err(format!(
            "the manifest is over the limit of {} bytes",
            limits.manifest_bytes
        ));
    }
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
    let text_of = |key: &str| -> Result<Option<String>, String> {
        match table.get(key) {
            None => Ok(None),
            Some(toml::Value::String(text)) => Ok(Some(text.clone())),
            Some(_) => Err(format!("`{key}` is not text")),
        }
    };
    let serves = match table.get("type") {
        Some(toml::Value::String(text)) => text.clone(),
        _ => return Err("`type` is missing or not text".to_owned()),
    };
    // An empty `paths` is the manifest's directory, as guatiao reads it.
    let paths = match text_list("paths")? {
        Some(paths) if !paths.is_empty() => paths,
        _ => vec![".".to_owned()],
    };
    let file = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("the manifest's file name is not UTF-8")?
        .to_owned();
    Ok(Script {
        manifest: path.to_path_buf(),
        file,
        serves,
        kinds: text_list("kinds")?.unwrap_or_default(),
        paths,
        module: text_of("module")?,
        main: text_of("main")?,
        child: text_list("child")?,
        limits: *limits,
    })
}

/// Whether `name` is a plain name a source may join onto a directory: no separator, drive or
/// stream colon, NUL or `..`, and not empty.
fn plain_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.contains(['/', '\\', ':', '\0'])
        || name.contains("..")
        || Path::new(name).is_absolute()
    {
        return Err(format!(
            "`{name}` is not a plain name: it is empty, or holds `/`, `\\`, `:` or `..`"
        ));
    }
    Ok(())
}

/// `entry` as a `/` path of normal components under the manifest's directory (`""` for it).
fn normal_entry(entry: &str) -> Result<String, String> {
    if entry.contains([':', '\0']) || (cfg!(not(windows)) && entry.contains('\\')) {
        return Err(format!("its `paths` entry `{entry}` holds `:` or `\\`"));
    }
    let mut parts = Vec::new();
    for part in Path::new(entry).components() {
        match part {
            Component::Normal(name) => parts.push(
                name.to_str()
                    .ok_or_else(|| format!("its `paths` entry `{entry}` is not UTF-8"))?
                    .to_owned(),
            ),
            Component::CurDir => {}
            _ => {
                return Err(format!(
                    "its `paths` entry `{entry}` leaves the manifest's directory"
                ));
            }
        }
    }
    Ok(parts.join("/"))
}

/// What a JavaScript library's `package.json` says of its entry file; its other members are not
/// read, and a `main` that is not text names none.
#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct PackageJson {
    main: crate::wire::Soft<Option<String>>,
}

/// The entry file a `package.json` names, when its text is an object with a `main` that is text.
fn package_main(text: &str) -> Option<String> {
    let package: OpaqueJson = serde_json::from_str(text).ok()?;
    if !package.is_object() {
        return None;
    }
    package.read::<PackageJson>()?.main.0
}

/// Every file a manifest's library is made of, by its name relative to the manifest's directory
/// with `/` as the separator: the manifest, and every file under each of its `paths`.
///
/// Nothing is read but metadata, and a library over a limit is refused before any file is opened.
///
/// # Errors
///
/// A `paths` entry that leaves the manifest's directory or has a symbolic link on its way, a
/// symbolic link or a `__pycache__` or a name that is not UTF-8 in the tree, a limit passed, or a
/// `module`, `main` or `child` that would run code the pin does not cover.
pub(super) fn bundle_files(script: &Script) -> Result<Files, String> {
    let root = script.manifest.parent().unwrap_or(Path::new("."));
    let limits = script.limits;
    if script.paths.len() > limits.paths as usize {
        return Err(format!(
            "its `paths` names {} entries, over the limit of {}",
            script.paths.len(),
            limits.paths
        ));
    }
    // Each entry once, and none under another: a tree is walked, and counted, once.
    let mut entries = std::collections::BTreeSet::new();
    for entry in &script.paths {
        entries.insert(normal_entry(entry)?);
    }
    let all: Vec<String> = entries.iter().cloned().collect();
    entries.retain(|entry| {
        !all.iter().any(|other| {
            other != entry && (other.is_empty() || entry.starts_with(&format!("{other}/")))
        })
    });
    let mut walk = Walk {
        root,
        limits,
        signature: format!("{}.sig", script.file),
        files: BTreeMap::new(),
        total: 0,
        counted: 0,
    };
    let manifest_len = std::fs::symlink_metadata(&script.manifest)
        .map_err(|error| format!("{}: {error}", script.manifest.display()))?
        .len();
    walk.files.insert(
        script.file.clone(),
        Member {
            path: script.manifest.clone(),
            len: manifest_len,
        },
    );
    for relative in &entries {
        let mut at = root.to_path_buf();
        for part in relative.split('/').filter(|part| !part.is_empty()) {
            at.push(part);
            let meta = std::fs::symlink_metadata(&at)
                .map_err(|error| format!("{}: {error}", at.display()))?;
            if meta.file_type().is_symlink() {
                return Err(format!("{} is a symbolic link", at.display()));
            }
        }
        walk.visit(&at, 0)?;
    }
    let files = walk.files;
    validate(script, &files)?;
    Ok(files)
}

struct Walk<'a> {
    root: &'a Path,
    limits: BundleLimits,
    signature: String,
    files: Files,
    total: u64,
    /// Files and directories seen, which the file limit counts together.
    counted: u64,
}

impl Walk<'_> {
    fn count(&mut self) -> Result<(), String> {
        self.counted += 1;
        if self.counted > u64::from(self.limits.files) {
            return Err(format!(
                "more than the limit of {} files and directories",
                self.limits.files
            ));
        }
        Ok(())
    }

    fn visit(&mut self, at: &Path, depth: u32) -> Result<(), String> {
        let meta =
            std::fs::symlink_metadata(at).map_err(|error| format!("{}: {error}", at.display()))?;
        if meta.file_type().is_symlink() {
            return Err(format!("{} is a symbolic link", at.display()));
        }
        if meta.is_dir() {
            self.count()?;
            if depth > self.limits.depth {
                return Err(format!(
                    "{} is deeper than the limit of {} directories",
                    at.display(),
                    self.limits.depth
                ));
            }
            let mut names = Vec::new();
            for entry in
                std::fs::read_dir(at).map_err(|error| format!("{}: {error}", at.display()))?
            {
                let path = entry
                    .map_err(|error| format!("{}: {error}", at.display()))?
                    .path();
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .ok_or_else(|| format!("{} has a name that is not UTF-8", path.display()))?
                    .to_owned();
                names.push((name, path));
                // A directory of millions of names is refused as it is listed.
                if names.len() as u64 > u64::from(self.limits.files) {
                    return Err(format!(
                        "{} holds more than the limit of {} entries",
                        at.display(),
                        self.limits.files
                    ));
                }
            }
            names.sort();
            for (name, path) in names {
                if name.eq_ignore_ascii_case(GENERATED) {
                    return Err(format!(
                        "{} holds bytecode no pin covers: remove it",
                        path.display()
                    ));
                }
                if at == self.root && (name == HELD || name == self.signature) {
                    continue;
                }
                self.visit(&path, depth + 1)?;
            }
        } else if meta.is_file() {
            self.count()?;
            if at.extension().is_some_and(|extension| {
                extension.eq_ignore_ascii_case("pyc") || extension.eq_ignore_ascii_case("pyo")
            }) {
                return Err(format!(
                    "{} is bytecode no pin covers: remove it",
                    at.display()
                ));
            }
            self.total = self.total.saturating_add(meta.len());
            if self.total > self.limits.total_bytes {
                return Err(format!(
                    "more than the limit of {} bytes ({} is the file that passes it)",
                    self.limits.total_bytes,
                    at.display()
                ));
            }
            let relative = at
                .strip_prefix(self.root)
                .map_err(|_| format!("{} is outside the manifest's directory", at.display()))?;
            let mut parts = Vec::new();
            for part in relative.components() {
                parts.push(
                    part.as_os_str()
                        .to_str()
                        .ok_or_else(|| format!("{} has a name that is not UTF-8", at.display()))?,
                );
            }
            self.files.insert(
                parts.join("/"),
                Member {
                    path: at.to_path_buf(),
                    len: meta.len(),
                },
            );
        }
        Ok(())
    }
}

/// The extensions, and the package files, that a library of `serves` is a `module` by.
fn module_files(serves: &str) -> Option<(&'static str, &'static str)> {
    match serves {
        "python" => Some(("py", "__init__.py")),
        "lua" => Some(("lua", "init.lua")),
        "rhai" => Some(("rhai", "")),
        "wasm" => Some(("wasm", "")),
        _ => None,
    }
}

/// Refuses a manifest whose `module`, `main` or `child` names code outside the bundle: what is
/// pinned is the files in `files`, and nothing else may be run for the library.
fn validate(script: &Script, files: &Files) -> Result<(), String> {
    if script.child.is_some() {
        return Err(
            "its manifest names `child`, which would run a local program that no pin covers"
                .to_owned(),
        );
    }
    let entries = script
        .paths
        .iter()
        .map(|entry| normal_entry(entry))
        .collect::<Result<Vec<_>, _>>()?;
    let under = |relative: &str| -> Vec<String> {
        entries
            .iter()
            .map(|entry| {
                if entry.is_empty() {
                    relative.to_owned()
                } else {
                    format!("{entry}/{relative}")
                }
            })
            .collect()
    };
    if let Some((extension, package)) = module_files(&script.serves) {
        let module = script
            .module
            .as_deref()
            .ok_or("its manifest names no `module`")?;
        plain_name(module).map_err(|why| format!("its `module` {why}"))?;
        // Python and Lua turn a dotted name into directories, so only that form is a module
        // of the bundle; Python also needs every parent package to be one.
        let mut stems = vec![module.replace('.', "/")];
        if !matches!(script.serves.as_str(), "python" | "lua") && module.contains('.') {
            stems.push(module.to_owned());
        }
        let found = stems.iter().any(|stem| {
            let mut wanted = under(&format!("{stem}.{extension}"));
            if !package.is_empty() {
                wanted.extend(under(&format!("{stem}/{package}")));
            }
            wanted.iter().any(|name| files.contains_key(name))
        });
        if script.serves == "python" && found {
            let parts: Vec<&str> = module.split('.').collect();
            let parents_are_packages = entries.iter().any(|entry| {
                (1..parts.len()).all(|n| {
                    let parent = parts[..n].join("/");
                    let init = if entry.is_empty() {
                        format!("{parent}/__init__.py")
                    } else {
                        format!("{entry}/{parent}/__init__.py")
                    };
                    files.contains_key(&init)
                })
            });
            if !parents_are_packages {
                return Err(format!(
                    "a parent package of its `module` `{module}` is not an `__init__.py` under its `paths` that the pin covers"
                ));
            }
        }
        if !found {
            return Err(format!(
                "its `module` `{module}` is not a file under its `paths` that the pin covers"
            ));
        }
    } else if let Some(module) = &script.module {
        plain_name(module).map_err(|why| format!("its `module` {why}"))?;
    }
    if script.serves == "js" {
        let mut mains: Vec<String> = script.main.iter().cloned().collect();
        if let Some(package) = files.get("package.json")
            && let Ok(text) = std::fs::read_to_string(&package.path)
            && let Some(main) = package_main(&text)
        {
            mains.push(main);
        }
        for main in mains {
            let relative = normal_entry(&main)
                .map_err(|_| format!("its entry file `{main}` leaves the manifest's directory"))?;
            if !files.contains_key(&relative) {
                return Err(format!(
                    "its entry file `{main}` is not a file the pin covers"
                ));
            }
        }
    }
    Ok(())
}

/// The SHA-256 a script library is pinned by, streamed: for each file in name order, the name's
/// length (8 bytes, big endian), the name, the content's length (8 bytes) and the content.
///
/// # Errors
///
/// A file that cannot be read, or that changed length while it was.
pub(super) fn bundle_sha256(files: &Files) -> std::io::Result<[u8; 32]> {
    let mut hash = sha2::Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    for (name, member) in files {
        // Read to the length the walk saw and one byte more, so a file that grew is noticed
        // without reading what it grew by.
        let mut file = File::open(&member.path)?.take(member.len + 1);
        hash.update((name.len() as u64).to_be_bytes());
        hash.update(name.as_bytes());
        hash.update(member.len.to_be_bytes());
        let mut seen = 0u64;
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            seen += read as u64;
            if seen > member.len {
                break;
            }
            hash.update(&buffer[..read]);
        }
        if seen != member.len {
            return Err(std::io::Error::other(format!(
                "{} changed length while it was read",
                member.path.display()
            )));
        }
    }
    Ok(hash.finalize().into())
}

/// The digest `manifest`'s library has now, read from its directory.
pub(super) fn bundle_digest(manifest: &Path, limits: &BundleLimits) -> Result<PeerId, String> {
    let script = read_manifest(manifest, limits)?;
    let sha = bundle_sha256(&bundle_files(&script)?).map_err(|error| error.to_string())?;
    Ok(PeerId::from_bytes(sha))
}

/// The SHA-256 a pin names for whatever is at `path`: a library or source file's own bytes, or a
/// manifest's bundle.
pub(super) fn pinned_sha256(path: &Path) -> std::io::Result<[u8; 32]> {
    let is_manifest = path
        .file_name()
        .is_some_and(|name| is_manifest_name(&name.to_string_lossy()));
    if !is_manifest {
        return Ok(sha2::Sha256::digest(std::fs::read(path)?).into());
    }
    let other = |message: String| std::io::Error::new(std::io::ErrorKind::InvalidInput, message);
    let script = read_manifest(path, &BundleLimits::default()).map_err(other)?;
    let files = bundle_files(&script).map_err(other)?;
    bundle_sha256(&files)
}

/// The manifests on `paths`: in each directory entry and its immediate subdirectories, and each
/// file entry that is one. Name order.
pub(super) fn manifests(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let named = |path: &Path| {
        path.is_file()
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(is_manifest_name)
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
    /// The provider kinds its pin record lets its code see and call through its host: none for a library no pin
    /// accepts, whatever the profile loads.
    pub reach: Vec<String>,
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
///
/// A library that cannot be pinned (a `paths` entry that escapes, a link, a `module` outside the
/// bundle, a limit passed) is refused under every profile that checks.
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
        let script = match read_manifest(&manifest, &policy.bundle_limits) {
            Ok(script) => script,
            Err(why) => {
                summary.skipped.push(format!("{shown}: {why}"));
                continue;
            }
        };
        if let Some(why) = account_provider_refusal(&script) {
            summary.refused.push(format!("{shown}: {why}"));
            continue;
        }
        if !script.kinds.iter().any(|kind| is_script_kind(kind)) {
            summary.skipped.push(format!(
                "{shown}: it declares no supported AI6 provider kind"
            ));
            continue;
        }
        // A `child` runs a local program no pin covers. Nothing is read for it: not the program,
        // not the library.
        if script.child.is_some() {
            summary.refused.push(format!(
                "{shown}: its manifest names `child`, which would run a local program that no pin covers: refused under every profile that checks"
            ));
            continue;
        }
        let gathered = bundle_files(&script).and_then(|files| {
            bundle_sha256(&files)
                .map(|sha| (files, sha))
                .map_err(|error| format!("{}: {error}", manifest.display()))
        });
        let (files, sha256) = match gathered {
            Ok(gathered) => gathered,
            Err(why) => {
                summary
                    .refused
                    .push(format!("{shown}: cannot be pinned: {why}"));
                continue;
            }
        };
        let digest = PeerId::from_bytes(sha256);
        let signature = std::fs::read(manifest.with_file_name(format!("{}.sig", script.file))).ok();
        // Only the SHA-256 is known to the pin check: the files are not held in one buffer, so
        // a pin by another digest cannot match.
        let check = policy.pins.check_digested(
            &script.file,
            &[],
            &sha256,
            signature.as_deref(),
            &verify_ed25519,
        );
        let reach = if matches!(check, PinCheck::Accepted(_)) {
            policy
                .pins
                .reach_digested(&script.file, &sha256, signature.as_deref(), &verify_ed25519)
        } else {
            Vec::new()
        };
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
                            reach,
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
                    reach: Vec::new(),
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
                    reach: Vec::new(),
                });
            }
            _ => accepted.push(Accepted {
                manifest,
                shown,
                serves: script.serves,
                reach,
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
    let mut declared = vec![format!("type={}", script.serves)];
    if let Some(module) = &script.module {
        declared.push(format!("module={module}"));
    }
    if let Some(main) = &script.main {
        declared.push(format!("main={main}"));
    }
    declared.push(format!("paths={}", script.paths.join(",")));
    summary.found.push(FoundLibrary {
        file: script.file.clone(),
        digest,
        kinds: script.kinds.clone(),
        declared,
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

/// Every entry under `dir` (files, and the directories that hold them) by `/` name; a link is an
/// error.
fn entries(dir: &Path, prefix: &str, out: &mut BTreeSet<String>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().into_string().map_err(|_| {
            std::io::Error::other("an entry of the copy has a name that is not UTF-8")
        })?;
        let relative = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            return Err(std::io::Error::other("the copy holds a symbolic link"));
        }
        out.insert(relative.clone());
        if kind.is_dir() {
            entries(&entry.path(), &relative, out)?;
        }
    }
    Ok(())
}

/// Whether `copy` holds the bundle's files and nothing else: no entry outside it, so a copy
/// someone added to is never reused.
fn exactly(copy: &Path, files: &Files) -> bool {
    let mut allowed: BTreeSet<String> = BTreeSet::from([HELD.to_owned()]);
    for name in files.keys() {
        let mut at = String::new();
        for part in name.split('/') {
            if !at.is_empty() {
                at.push('/');
            }
            at.push_str(part);
            allowed.insert(at.clone());
        }
    }
    let mut found = BTreeSet::new();
    entries(copy, "", &mut found).is_ok() && found == allowed
}

/// Writes the bundle into `directory` as `sha256-HEX.script/`, unless a copy of that name already
/// holds exactly the bundle, and returns it with a shared lock held on it. The copy is read-only,
/// and on Windows reachable by its owner alone.
pub(super) fn copy_bundle(
    directory: &Path,
    digest: &PeerId,
    files: &Files,
    script: &Script,
) -> std::io::Result<(PathBuf, Option<File>)> {
    std::fs::create_dir_all(directory)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(windows)]
    restrict_to_owner(directory)?;
    let target = directory.join(format!("sha256-{}.{SCRIPT_COPY}", digest.hex()));
    let whole = |at: &Path| {
        exactly(at, files)
            && bundle_digest(&at.join(&script.file), &script.limits)
                .is_ok_and(|held| held == *digest)
    };
    if std::fs::symlink_metadata(&target).is_ok_and(|meta| meta.is_dir()) && whole(&target) {
        return Ok((target.clone(), hold_copy(&target.join(HELD))));
    }
    let partial = directory.join(format!(
        ".partial-{}-{}",
        std::process::id(),
        digest.hex().get(..12).unwrap_or("copy")
    ));
    if std::fs::symlink_metadata(&partial).is_ok() {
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
        let copied = std::io::copy(&mut File::open(&from.path)?.take(from.len + 1), &mut copy)?;
        if copied != from.len {
            return Err(std::io::Error::other(format!(
                "{} changed length while it was copied",
                from.path.display()
            )));
        }
        copy.sync_all()?;
    }
    File::create(partial.join(HELD))?;
    if !whole(&partial) {
        make_writable(&partial)?;
        std::fs::remove_dir_all(&partial)?;
        return Err(std::io::Error::other("changed after it was verified"));
    }
    if std::fs::symlink_metadata(&target).is_ok() {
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

/// Leaves `directory` and its contents reachable by the account the process runs as, named by
/// the SID of its token (`whoami /user`). The directory grants full control to that account
/// alone, and existing children inherit the resulting ACL.
#[cfg(windows)]
pub(super) fn restrict_to_owner(directory: &Path) -> std::io::Result<()> {
    use std::process::Command;
    let system = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .ok_or_else(|| std::io::Error::other("no SystemRoot"))?
        .join("System32");
    let run = |program: &str, args: &[&std::ffi::OsStr]| -> std::io::Result<String> {
        let output = Command::new(system.join(program)).args(args).output()?;
        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        } else {
            Err(std::io::Error::other(format!("{program} failed")))
        }
    };
    use std::ffi::OsStr;
    let who = run(
        "whoami.exe",
        &[
            OsStr::new("/user"),
            OsStr::new("/fo"),
            OsStr::new("csv"),
            OsStr::new("/nh"),
        ],
    )?;
    let mut fields = who
        .trim()
        .split("\",\"")
        .map(|field| field.trim_matches('"'));
    let (account, sid) = match (fields.next(), fields.next()) {
        (Some(account), Some(sid)) if sid.starts_with("S-1-") => {
            (account.to_owned(), sid.to_owned())
        }
        _ => {
            return Err(std::io::Error::other(
                "the process token's SID was not read",
            ));
        }
    };
    let icacls = |args: Vec<std::ffi::OsString>| -> std::io::Result<String> {
        let refs: Vec<&OsStr> = args.iter().map(|arg| arg.as_os_str()).collect();
        run("icacls.exe", &refs)
    };
    let dir = directory.as_os_str().to_owned();
    icacls(vec![dir.clone(), "/inheritance:r".into()])?;
    icacls(vec![
        dir.clone(),
        "/grant:r".into(),
        format!("*{sid}:(OI)(CI)F").into(),
    ])?;
    // Whatever else is still named is removed, then the listing must name the account alone.
    for _ in 0..2 {
        let listing = icacls(vec![dir.clone()])?;
        let others: Vec<String> = acl_names(&listing, directory)
            .into_iter()
            .filter(|name| !name.eq_ignore_ascii_case(&account))
            .collect();
        if others.is_empty() {
            return inherit_child_acls(directory, &|parent| {
                icacls(vec![
                    parent.join("*").into_os_string(),
                    "/reset".into(),
                    "/C".into(),
                    "/L".into(),
                ])
                .map(|_| ())
            });
        }
        for name in others {
            icacls(vec![dir.clone(), "/remove:g".into(), name.into()])?;
        }
    }
    Err(std::io::Error::other(
        "the verified directory still grants access to an account besides its owner",
    ))
}

/// Resets one level at a time because `icacls /T` follows directory junctions even with `/L`.
#[cfg(windows)]
fn inherit_child_acls(
    directory: &Path,
    reset: &impl Fn(&Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

    let mut children = std::fs::read_dir(directory)?.peekable();
    // The wildcard leaves the parent ACL in place, and an unmatched wildcard is an error.
    if children.peek().is_some() {
        reset(directory)?;
    }
    for child in children {
        let child = child?;
        if child.file_type()?.is_dir()
            && child.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
        {
            inherit_child_acls(&child.path(), reset)?;
        }
    }
    Ok(())
}

/// The account names an `icacls` listing of `directory` shows access entries for.
#[cfg(windows)]
fn acl_names(listing: &str, directory: &Path) -> Vec<String> {
    let shown = directory.display().to_string();
    let mut names = Vec::new();
    for line in listing.lines() {
        let entry = line.strip_prefix(&shown).unwrap_or(line).trim();
        if let Some((name, rights)) = entry.split_once(":(") {
            if !rights.is_empty() && !name.is_empty() {
                names.push(name.trim().to_owned());
            }
        }
    }
    names
}

#[cfg(unix)]
fn walk_permissions(path: &Path, dir: u32, file: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Err(std::io::Error::other("the copy holds a symbolic link"));
    }
    if meta.is_dir() {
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

/// Sets the read-only attribute of every file under `path` (never following a link).
#[cfg(windows)]
fn walk_attributes(path: &Path, read_only: bool) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Err(std::io::Error::other("the copy holds a symbolic link"));
    }
    if meta.is_dir() {
        for entry in std::fs::read_dir(path)? {
            walk_attributes(&entry?.path(), read_only)?;
        }
        Ok(())
    } else {
        let mut permissions = meta.permissions();
        permissions.set_readonly(read_only);
        std::fs::set_permissions(path, permissions)
    }
}

/// Makes `path` and everything under it writable, so it can be removed.
pub(super) fn make_writable(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        walk_permissions(path, 0o700, 0o600)
    }
    #[cfg(windows)]
    {
        walk_attributes(path, false)
    }
    #[cfg(not(any(unix, windows)))]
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
    #[cfg(windows)]
    {
        walk_attributes(path, true)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        Ok(())
    }
}

/// The source types that run every library in one interpreter of the process: guatiao's Python source keeps one
/// CPython per process, and its `guatiao.host._scopes` holds the host of every library, so a library can use another's
/// scope. Their libraries can only share a reach.
const SHARED_INTERPRETER: &[&str] = &["python"];

/// The libraries of the type `serves`, grouped by the provider kinds each group is served at, with the manifests of
/// each, and the weakening that grouping carries.
///
/// A library is served at its own reach, except where its source runs all libraries in one interpreter
/// ([`SHARED_INTERPRETER`]): there reach is no boundary between them, so each is served at the union of their reaches.
/// The weakening names each library the union widens and the kinds it adds.
pub(super) fn reach_groups(
    serves: &str,
    scripts: &[Accepted],
) -> (BTreeMap<Vec<String>, Vec<Value>>, Option<String>) {
    let mine: Vec<&Accepted> = scripts
        .iter()
        .filter(|script| script.serves == serves)
        .collect();
    let shared = SHARED_INTERPRETER.contains(&serves);
    let union: Vec<String> = if shared {
        let mut union: Vec<String> = mine
            .iter()
            .flat_map(|script| script.reach.iter().cloned())
            .collect();
        union.sort();
        union.dedup();
        union
    } else {
        Vec::new()
    };
    let mut widened: Vec<String> = Vec::new();
    let mut groups: BTreeMap<Vec<String>, Vec<Value>> = BTreeMap::new();
    for script in mine {
        let Some(path) = script.manifest.to_str() else {
            continue;
        };
        let reach = if shared {
            let added: Vec<&str> = union
                .iter()
                .filter(|kind| !script.reach.contains(kind))
                .map(String::as_str)
                .collect();
            if !added.is_empty() {
                widened.push(format!("{} gains {}", script.shown, added.join(", ")));
            }
            union.clone()
        } else {
            script.reach.clone()
        };
        groups
            .entry(reach)
            .or_default()
            .push(Value::from(path.to_owned()));
    }
    widened.sort();
    let weakening = (!widened.is_empty()).then(|| {
        format!(
            "{serves} libraries share one interpreter, so none is kept from another's host: every one is served at the union of their reaches ({}); {}",
            union.join(", "),
            widened.join("; ")
        )
    });
    (groups, weakening)
}

/// Adds each accepted source file to `registry` with the manifests of the type it serves and
/// `kinds` (the kind descriptions a provider written in a script is built against), refreshes,
/// and reports what loaded and what did not in `summary`. `copies` is the directory a copy of a source
/// file for another reach goes in (a private one beside `kinds` when `None`); the copies are returned
/// with the file each was made from, still held.
pub(super) fn serve(
    registry: &mut Registry,
    sources: &[AcceptedSource],
    scripts: &[Accepted],
    settings: &BTreeMap<String, Map>,
    kinds: &Path,
    copies: Option<&Path>,
    summary: &mut PluginScanSummary,
) -> Vec<(Held, PathBuf)> {
    serve_with(
        registry,
        sources,
        scripts,
        settings,
        kinds,
        copies,
        summary,
        Registry::add_source_file,
        Registry::scope_source,
    )
}

/// [`serve`] with the two calls into the registry given, so a test can make either fail.
#[expect(
    clippy::too_many_arguments,
    reason = "serve's own, and the two registry calls"
)]
pub(super) fn serve_with(
    registry: &mut Registry,
    sources: &[AcceptedSource],
    scripts: &[Accepted],
    settings: &BTreeMap<String, Map>,
    kinds: &Path,
    copies: Option<&Path>,
    summary: &mut PluginScanSummary,
    add: impl Fn(&mut Registry, &Path, &Map) -> Result<String, SourceError>,
    scope: impl Fn(&mut Registry, &str, &[&str]) -> Result<(), SourceError>,
) -> Vec<(Held, PathBuf)> {
    let mut made = Vec::new();
    for script in scripts {
        if !sources.iter().any(|source| source.serves == script.serves) {
            summary.failed.push(format!(
                "{}: no source file for type `{}` is on the plugin paths",
                script.shown, script.serves
            ));
        }
    }
    let mut added = false;
    // The names a source was added under (a copy of the file for each reach but the first) and what to show.
    let mut named: Vec<(String, String)> = Vec::new();
    for source in sources {
        // A source's libraries share one host scope, so the libraries are served by one source per set of
        // kinds their pins approve.
        let (groups, weakening) = reach_groups(&source.serves, scripts);
        if groups.is_empty() {
            continue;
        }
        if let Some(weakening) = weakening
            && !summary.weakened.contains(&weakening)
        {
            summary.weakened.push(weakening);
        }
        let mut config = settings
            .get(&source.serves)
            .cloned()
            .unwrap_or_else(Map::new);
        // The scan alone says which libraries a source serves: a directory or a manifest an
        // operator names here would load code no pin covers.
        for key in ["dirs", "manifests"] {
            if config.remove(key).is_some() {
                summary.failed.push(format!(
                    "source settings for `{}` name `{key}`, which the scan sets itself: ignored",
                    source.serves
                ));
            }
        }
        if source.serves == "python" {
            if config.get("isolation").is_none() {
                config.set("isolation", "isolated");
            }
            summary.notes.push(format!(
                "{}: PYTHONPYCACHEPREFIX cannot be set: the source ignores PYTHON* variables and takes no setting for it; under strict the verified copy is read-only, so no bytecode is written beside the code",
                source.shown
            ));
        }
        for (number, (reach, manifests)) in groups.into_iter().enumerate() {
            let mut config = config.clone();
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
            let path = if number == 0 {
                source.path.clone()
            } else {
                let directory = copies.or_else(|| kinds.parent());
                let copy = directory
                    .ok_or_else(|| {
                        std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "no directory for the copy",
                        )
                    })
                    .and_then(|directory| scoped_copy(directory, &source.path, &reach))
                    .and_then(|held| held.still_whole().map(|()| held));
                match copy {
                    Ok(held) => {
                        let path = held.copy.clone();
                        made.push((held, source.path.clone()));
                        path
                    }
                    Err(error) => {
                        summary.failed.push(format!(
                            "{}: the source file could not be copied for libraries of another reach: {error}",
                            source.shown
                        ));
                        continue;
                    }
                }
            };
            match add(registry, &path, &config) {
                Ok(name) => {
                    // Before the first refresh opens a library: nothing a library holds widens this. A source that
                    // cannot be scoped fails the whole serve, so no library opens at the host of every provider.
                    let kinds: Vec<&str> = reach.iter().map(String::as_str).collect();
                    if let Err(error) = scope(registry, &name, &kinds) {
                        summary.failed.push(format!(
                            "{}: its reach could not be set, so no script library is served: {error}",
                            source.shown
                        ));
                        return made;
                    }
                    named.push((name, source.shown.clone()));
                    added = true;
                }
                Err(error) => summary.failed.push(format!("{}: {error}", source.shown)),
            }
        }
    }
    if !added {
        return made;
    }
    let refreshed = registry.refresh();
    let shown = |name: &str, id: &str| format!("{id} (a {name} library)");
    for served in &refreshed.loaded {
        summary.loaded.push(shown(
            named
                .iter()
                .find(|(name, _)| *name == served.source)
                .map_or(served.source.as_str(), |(_, shown)| shown.as_str()),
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
    made
}

/// A copy of the source file `from` in `directory`, named by the file's digest and by `reach`, so a source of the same
/// type can serve libraries of another reach (a source is named by its path, and one path is one scope) and no two
/// source files, whatever they are called, can share a copy. It is written, read-only and held, as a verified copy is
/// (owner-only on Windows), and checked to hold what `from` held.
pub(super) fn scoped_copy(
    directory: &Path,
    from: &Path,
    reach: &[String],
) -> std::io::Result<Held> {
    let bytes = std::fs::read(from)?;
    let digest = library_pin(&bytes);
    let tag = sha2::Sha256::digest(reach.join("\n").as_bytes());
    let tag: String = tag
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let stem = format!("sha256-{}-reach-{tag}", digest.hex());
    let copy = copy_verified_as(directory, &stem, &digest, &bytes)?;
    Held::new(copy, digest)
}

/// Why a script library may not declare `account_provider`: the kind is handed an account's credential, so only a native
/// library, which a pin or a signature covers byte for byte as a file, may serve it.
fn account_provider_refusal(script: &Script) -> Option<String> {
    script.kinds.iter().any(|kind| kind == "account_provider").then(|| {
        "it declares `account_provider`, which only a native library may serve: a script library would be handed the account's credential".to_owned()
    })
}

/// The manifests on `paths` with no check, as the `off` profile takes them.
pub(super) fn unchecked(
    paths: &[PathBuf],
    limits: &BundleLimits,
    summary: &mut PluginScanSummary,
) -> Vec<Accepted> {
    let mut accepted = Vec::new();
    for manifest in manifests(paths) {
        let shown = manifest.display().to_string();
        let script = match read_manifest(&manifest, limits) {
            Ok(script) => script,
            Err(why) => {
                summary.skipped.push(format!("{shown}: {why}"));
                continue;
            }
        };
        if let Some(why) = account_provider_refusal(&script) {
            summary.refused.push(format!("{shown}: {why}"));
        } else if script.kinds.iter().any(|kind| is_script_kind(kind)) {
            accepted.push(Accepted {
                manifest,
                shown,
                serves: script.serves,
                reach: Vec::new(),
            });
        } else {
            summary.skipped.push(format!(
                "{shown}: it declares no supported AI6 provider kind"
            ));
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
