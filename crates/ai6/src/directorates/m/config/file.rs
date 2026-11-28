//! A directory of family files: [`FileProvider`].

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::{
    ConfigDefinitions, ConfigProvider, ConfigRecord, ConfigRevision, ConfigScope, ConfigSnapshot,
    Layer, RENAMED_FILES, assemble, assemble_loading, check_placement, conflict, merged,
    provider_limits, unknown_table,
};
use crate::bootstrap::format::{self, EXTENSIONS, Format};
use crate::directorates::m::roster::{RosterError, RosterErrorKind, error, error_of};
use crate::directorates::registry::store::replace_file;

/// The directory of a Station's own family files under the provider's root.
const STATIONS_DIR: &str = "stations";

/// Configuration in a directory, one file per family ([`ConfigRecord::file`]), each with the
/// extension `cfg`, `toml`, `json`, `yaml` or `yml` ([`format`](crate::bootstrap::format)). A
/// Station's own records are in `stations/<id>/` beside them, for the families that take them. A
/// missing file holds no records; two files for one family make the configuration invalid.
///
/// Its revision is a digest of every family file of the view, global and the Station's own,
/// with their relative paths, so asking for changes reads them but parses nothing until one
/// differs. The files are edited by hand or through version control, so the provider takes no
/// [`put`](ConfigProvider::put) and no [`remove`](ConfigProvider::remove), and of who edits
/// them only someone on this host ([`remove_on_host`](ConfigProvider::remove_on_host)).
#[derive(Debug, Clone)]
pub struct FileProvider {
    root: PathBuf,
}

/// The family files of one directory: each family file's stem, the path found, if any.
type Found = BTreeMap<&'static str, PathBuf>;

impl FileProvider {
    /// The configuration in `root`. Nothing is read until the provider is asked.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The configuration directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn scope_dir(&self, scope: &ConfigScope) -> Result<PathBuf, RosterError> {
        match scope {
            ConfigScope::Global => Ok(self.root.clone()),
            ConfigScope::Station(id) if ConfigScope::is_plain(id) => {
                Ok(self.root.join(STATIONS_DIR).join(id))
            }
            ConfigScope::Station(id) => Err(error(format!(
                "station:{id} cannot name a directory of family files"
            ))),
        }
    }

    /// The family files present in `dir`.
    fn found(dir: &Path) -> Result<Found, RosterError> {
        let mut found = Found::new();
        let stems: std::collections::BTreeSet<&'static str> = ConfigRecord::ALL
            .into_iter()
            .map(ConfigRecord::file)
            .collect();
        for (old, new) in RENAMED_FILES {
            for extension in EXTENSIONS {
                if dir.join(format!("{old}.{extension}")).is_file() {
                    return Err(error(format!(
                        "{}: the family file `{old}` is now `{new}`",
                        dir.join(format!("{old}.{extension}")).display()
                    )));
                }
            }
        }
        for stem in stems {
            let mut present = Vec::new();
            for extension in EXTENSIONS {
                let path = dir.join(format!("{stem}.{extension}"));
                match fs::metadata(&path) {
                    Ok(metadata) if metadata.is_file() => present.push(path),
                    Ok(_) => {}
                    Err(failure) if failure.kind() == io::ErrorKind::NotFound => {}
                    Err(failure) => return Err(unavailable(&path, &failure)),
                }
            }
            match present.len() {
                0 => {}
                1 => {
                    found.insert(stem, present.remove(0));
                }
                _ => {
                    let names: Vec<String> = present
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect();
                    return Err(error(format!(
                        "{} are the same family; keep one of them",
                        names.join(" and ")
                    )));
                }
            }
        }
        Ok(found)
    }

    /// The scopes a view reads: global, and `station`'s own when it names one.
    fn view_scopes(station: &str) -> Vec<ConfigScope> {
        let mut scopes = vec![ConfigScope::Global];
        if !station.is_empty() {
            scopes.push(ConfigScope::of_station(station));
        }
        scopes
    }

    /// The digest of every family file of `station`'s view.
    fn digest(&self, station: &str) -> Result<ConfigRevision, RosterError> {
        let mut digest = Sha256::new();
        for scope in Self::view_scopes(station) {
            for path in Self::found(&self.scope_dir(&scope)?)?.values() {
                let bytes = fs::read(path).map_err(|failure| unavailable(path, &failure))?;
                let relative = path.strip_prefix(&self.root).unwrap_or(path);
                let name = relative.to_string_lossy();
                digest.update((name.len() as u64).to_le_bytes());
                digest.update(name.as_bytes());
                digest.update((bytes.len() as u64).to_le_bytes());
                digest.update(&bytes);
            }
        }
        let digest = digest.finalize();
        let mut number = [0; 8];
        number.copy_from_slice(&digest[..8]);
        Ok(ConfigRevision::new(u64::from_le_bytes(number)))
    }

    /// `station`'s view built by `assemble`.
    fn build(&self, station: &str, assemble: Assembler) -> Result<ConfigSnapshot, RosterError> {
        // The revision is taken before the files are parsed, so a file changed in between
        // shows up as a change on the next poll rather than being missed.
        let revision = self.digest(station)?;
        let global = self.layer(&ConfigScope::Global)?;
        let view = if station.is_empty() {
            global
        } else {
            merged(&global, &self.layer(&ConfigScope::of_station(station))?)
        };
        assemble(revision, &view, Some(&self.root), &self.root.display())
    }

    /// The records of every family file at `scope`.
    fn layer(&self, scope: &ConfigScope) -> Result<Layer, RosterError> {
        let mut layer = Layer::new();
        for (stem, path) in Self::found(&self.scope_dir(scope)?)? {
            read_family(stem, &path, scope, &mut layer)?;
        }
        Ok(layer)
    }
}

/// [`assemble`] or [`assemble_loading`]: what builds a view into a snapshot.
type Assembler = fn(
    ConfigRevision,
    &Layer,
    Option<&Path>,
    &dyn std::fmt::Display,
) -> Result<ConfigSnapshot, RosterError>;

fn unavailable(path: &Path, failure: &io::Error) -> RosterError {
    error_of(
        RosterErrorKind::Unavailable,
        format!("{}: {failure}", path.display()),
    )
}

/// Reads the family file `path` (stem `stem`) into `layer`. A whole-file family's record is
/// the document; `plugins` is `[[library]]` entries keyed by their `file`; otherwise each
/// top-level table names a family the file holds: a table family's entries are its records,
/// a singleton's table is its one record.
fn read_family(
    stem: &str,
    path: &Path,
    scope: &ConfigScope,
    layer: &mut Layer,
) -> Result<(), RosterError> {
    let in_file = |reason: &dyn std::fmt::Display| error(format!("{}: {reason}", path.display()));
    let text = fs::read_to_string(path).map_err(|failure| unavailable(path, &failure))?;
    let document = format::parse(path, &text).map_err(|reason| in_file(&reason))?;
    let mut document = serde_json::to_value(guatiao_serde::Serializable::from(&document))
        .map_err(|reason| in_file(&reason))?;
    // A record says the same whichever format wrote it; TOML's writer alone moves sub-tables last.
    document.sort_all_objects();
    let serde_json::Value::Object(document) = document else {
        return Err(in_file(&"the document is not a table"));
    };
    if let Some(record) = ConfigRecord::ALL
        .into_iter()
        .find(|record| record.file() == stem && record.is_whole_file())
    {
        check_placement(record, scope, ConfigRecord::SINGLETON_KEY, &path.display())?;
        layer.entry(record).or_default().insert(
            ConfigRecord::SINGLETON_KEY.to_owned(),
            serde_json::Value::Object(document),
        );
        return Ok(());
    }
    if stem == ConfigRecord::Plugin.file() {
        let records = layer.entry(ConfigRecord::Plugin).or_default();
        for (name, value) in document {
            let serde_json::Value::Array(libraries) = value.clone() else {
                return Err(in_file(&format!("unknown key `{name}`")));
            };
            if name != "library" {
                return Err(in_file(&format!("unknown key `{name}`")));
            }
            for library in libraries {
                let serde_json::Value::Object(mut library) = library else {
                    return Err(in_file(&"a [[library]] entry is not a table"));
                };
                let Some(serde_json::Value::String(file)) = library.remove("file") else {
                    return Err(in_file(&"a [[library]] entry names no file"));
                };
                check_placement(ConfigRecord::Plugin, scope, &file, &path.display())?;
                if records
                    .insert(file.clone(), serde_json::Value::Object(library))
                    .is_some()
                {
                    return Err(in_file(&format!("library {file:?} is given twice")));
                }
            }
        }
        return Ok(());
    }
    for (name, value) in document {
        let record = ConfigRecord::from_name(&name)
            .filter(|record| record.file() == stem)
            .ok_or_else(|| in_file(&unknown_table(&name)))?;
        let records = layer.entry(record).or_default();
        if record.is_singleton() {
            if !value.is_object() {
                return Err(in_file(&format!("`{name}` is not a table")));
            }
            check_placement(record, scope, ConfigRecord::SINGLETON_KEY, &path.display())?;
            records.insert(ConfigRecord::SINGLETON_KEY.to_owned(), value);
            continue;
        }
        let serde_json::Value::Object(entries) = value else {
            return Err(in_file(&format!("`{name}` is not a table")));
        };
        for (key, definition) in entries {
            check_placement(record, scope, &key, &path.display())?;
            records.insert(key, definition);
        }
    }
    Ok(())
}

/// `path` of a TOML header line, as its dotted keys, quotes taken off; `None` for another line.
fn toml_header(line: &str) -> Option<Vec<String>> {
    let line = line.trim();
    if !line.starts_with('[') {
        return None;
    }
    let body = line.trim_start_matches('[');
    let end = body.find(']').filter(|_| !line.starts_with("[]"))?;
    let mut parts = Vec::new();
    let mut part = String::new();
    let mut quote = None;
    for c in body[..end].chars() {
        match (quote, c) {
            (Some(open), _) if open == c => quote = None,
            (Some(_), _) => part.push(c),
            (None, '"' | '\'') => quote = Some(c),
            (None, '.') => parts.push(std::mem::take(&mut part)),
            (None, c) if c.is_whitespace() => {}
            (None, c) => part.push(c),
        }
    }
    parts.push(part);
    Some(parts)
}

/// `text` without the tables at `target` and under it. A comment just above the next table
/// stays with that table. Good only for the common shape of a file: the caller checks the result
/// by reading it.
fn without_toml_table(text: &str, target: &[String]) -> String {
    let mut kept: Vec<&str> = Vec::new();
    let mut dropping = false;
    let mut pending: Vec<&str> = Vec::new();
    for line in text.split_inclusive('\n') {
        if let Some(header) = toml_header(line) {
            let inside = header.len() >= target.len() && header[..target.len()] == *target;
            if dropping && !inside {
                kept.append(&mut pending);
            }
            pending.clear();
            dropping = inside;
        }
        if !dropping {
            kept.push(line);
        } else {
            let trimmed = line.trim_start();
            if trimmed.starts_with('#') || trimmed.is_empty() {
                pending.push(line);
            } else {
                pending.clear();
            }
        }
    }
    kept.append(&mut pending);
    kept.concat()
}

/// A document's table of records with those that hold nothing taken away, so `[agent]` left with
/// no Agent reads the same as no `[agent]` at all.
fn without_empty_families(
    document: &serde_json::Map<String, serde_json::Value>,
) -> serde_json::Map<String, serde_json::Value> {
    let empty = |value: &serde_json::Value| {
        value.as_object().is_some_and(serde_json::Map::is_empty)
            || value.as_array().is_some_and(Vec::is_empty)
    };
    document
        .iter()
        .filter(|(_, value)| !empty(value))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

impl FileProvider {
    /// The text of a family file without one record, checked by reading it back: a comment-keeping
    /// edit of a TOML file when that comes out right, else the document written again, which
    /// loses its comments.
    fn text_without(
        path: &Path,
        text: &str,
        record: ConfigRecord,
        key: &str,
    ) -> Result<String, RosterError> {
        let in_file =
            |reason: &dyn std::fmt::Display| error(format!("{}: {reason}", path.display()));
        let read = |text: &str| -> Result<serde_json::Map<String, serde_json::Value>, RosterError> {
            let document = format::parse(path, text).map_err(|reason| in_file(&reason))?;
            let mut document = serde_json::to_value(guatiao_serde::Serializable::from(&document))
                .map_err(|reason| in_file(&reason))?;
            document.sort_all_objects();
            match document {
                serde_json::Value::Object(document) => Ok(document),
                _ => Err(in_file(&"the document is not a table")),
            }
        };
        let mut wanted = read(text)?;
        let name = if record == ConfigRecord::Plugin {
            "library"
        } else {
            record.name()
        };
        let mut target = vec![name.to_owned()];
        if record == ConfigRecord::Plugin {
            if let Some(serde_json::Value::Array(libraries)) = wanted.get_mut(name) {
                libraries
                    .retain(|library| library.get("file").and_then(|f| f.as_str()) != Some(key));
            }
        } else if record.is_singleton() {
            wanted.remove(name);
        } else {
            if let Some(serde_json::Value::Object(records)) = wanted.get_mut(name) {
                records.remove(key);
            }
            target.push(key.to_owned());
        }
        let wanted = without_empty_families(&wanted);
        let same = |candidate: &str| {
            read(candidate).is_ok_and(|document| without_empty_families(&document) == wanted)
        };
        let format = Format::for_path(path).map_err(|reason| in_file(&reason))?;
        // A `.cfg` file may name its format on its first line, which stays where it is.
        let (first, named) = match text.split_once('\n') {
            Some((first, _)) if first.starts_with("#!") => (
                format!("{first}\n"),
                first
                    .rsplit(|c: char| !c.is_ascii_alphanumeric())
                    .next()
                    .and_then(Format::for_extension),
            ),
            _ => (String::new(), None),
        };
        let format = named.unwrap_or(format);
        if format == Format::Toml && record != ConfigRecord::Plugin {
            let edited = without_toml_table(text, &target);
            if same(&edited) {
                return Ok(edited);
            }
        }
        let rewritten = format::to_string(format, &serde_json::Value::Object(wanted.clone()))
            .map_err(|reason| in_file(&reason))?;
        let rewritten = format!("{first}{rewritten}");
        if same(&rewritten) {
            Ok(rewritten)
        } else {
            Err(in_file(
                &"could not be written without the record; edit it by hand",
            ))
        }
    }
}

impl ConfigProvider for FileProvider {
    /// Takes the record out of its family file, or removes the file of a whole-file family, once
    /// every view it leaves is acceptable. Another program's edit in the meantime is refused
    /// ([`RosterErrorKind::Conflict`]).
    fn remove_on_host(
        &self,
        record: ConfigRecord,
        scope: &ConfigScope,
        key: &str,
    ) -> Result<Option<ConfigRevision>, RosterError> {
        let dir = self.scope_dir(scope)?;
        let Some(path) = Self::found(&dir)?.remove(record.file()) else {
            return Ok(None);
        };
        let mut layer = self.layer(scope)?;
        let held = layer
            .get_mut(&record)
            .and_then(|records| records.remove(key));
        if held.is_none() {
            return Ok(None);
        }
        let revision = self.digest("")?;
        let source = self.root.display();
        match scope {
            ConfigScope::Global => {
                let base = Some(self.root.as_path());
                assemble(revision, &layer, base, &source)?;
                for station in self.scopes()? {
                    if station != ConfigScope::Global {
                        let view = merged(&layer, &self.layer(&station)?);
                        assemble(revision, &view, base, &source)?;
                    }
                }
            }
            ConfigScope::Station(_) => {
                let view = merged(&self.layer(&ConfigScope::Global)?, &layer);
                let base = Some(self.root.as_path());
                assemble(revision, &view, base, &source)?;
            }
        }
        let text = fs::read_to_string(&path).map_err(|failure| unavailable(&path, &failure))?;
        let edited = if record.is_whole_file() {
            None
        } else {
            Some(Self::text_without(&path, &text, record, key)?)
        };
        let now = fs::read_to_string(&path).map_err(|failure| unavailable(&path, &failure))?;
        if now != text {
            return Err(conflict(record, key));
        }
        match edited {
            Some(edited) => replace_file(
                &path,
                edited.as_bytes(),
                provider_limits(&self.layer(&ConfigScope::Global)?)?.replace_retry,
            ),
            None => fs::remove_file(&path),
        }
        .map_err(|failure| unavailable(&path, &failure))?;
        self.digest(match scope {
            ConfigScope::Global => "",
            ConfigScope::Station(id) => id,
        })
        .map(Some)
    }

    fn load(&self, station: &str) -> Result<ConfigSnapshot, RosterError> {
        self.build(station, assemble)
    }

    fn load_degraded(&self, station: &str) -> Result<ConfigSnapshot, RosterError> {
        self.build(station, assemble_loading)
    }

    fn changes_since(
        &self,
        station: &str,
        since: ConfigRevision,
    ) -> Result<Option<ConfigSnapshot>, RosterError> {
        if self.digest(station)? == since {
            return Ok(None);
        }
        self.load(station).map(Some)
    }

    fn revision(&self, station: &str) -> Result<ConfigRevision, RosterError> {
        self.digest(station)
    }

    fn scopes(&self) -> Result<Vec<ConfigScope>, RosterError> {
        let mut scopes = vec![ConfigScope::Global];
        let stations = self.root.join(STATIONS_DIR);
        let entries = match fs::read_dir(&stations) {
            Ok(entries) => entries,
            Err(failure) if failure.kind() == io::ErrorKind::NotFound => return Ok(scopes),
            Err(failure) => return Err(unavailable(&stations, &failure)),
        };
        for entry in entries {
            let entry = entry.map_err(|failure| unavailable(&stations, &failure))?;
            if entry.path().is_dir()
                && let Some(id) = entry.file_name().to_str()
                && ConfigScope::is_plain(id)
            {
                scopes.push(ConfigScope::of_station(id));
            }
        }
        scopes.sort();
        Ok(scopes)
    }

    /// The family's records at `scope` as JSON; the files themselves are edited by hand, so
    /// the directory takes no [`put`](ConfigProvider::put).
    fn definitions(
        &self,
        record: ConfigRecord,
        scope: &ConfigScope,
    ) -> Result<ConfigDefinitions, RosterError> {
        let station = match scope {
            ConfigScope::Global => "",
            ConfigScope::Station(id) => id,
        };
        let revision = self.digest(station)?;
        let records = self
            .layer(scope)?
            .remove(&record)
            .unwrap_or_default()
            .into_iter()
            .collect();
        Ok(ConfigDefinitions {
            revision,
            records,
            writable: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, name: &str, text: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(name), text).unwrap();
    }

    #[test]
    fn a_config_directory_changes_when_a_family_file_does() {
        let root = tempfile::tempdir().unwrap();
        let provider = FileProvider::new(root.path());
        let empty = provider.load("").unwrap();
        assert_eq!(empty.roster.operations().count(), 0);
        assert!(
            provider
                .changes_since("", empty.revision)
                .unwrap()
                .is_none()
        );

        write(root.path(), "operations.toml", "[operation.G]\n");
        let changed = provider.changes_since("", empty.revision).unwrap().unwrap();
        assert_eq!(changed.roster.operation("G").unwrap().id, "G");
        assert!(
            provider
                .changes_since("", changed.revision)
                .unwrap()
                .is_none()
        );

        // A file of no family is not a change.
        write(root.path(), "notes.toml", "");
        assert!(
            provider
                .changes_since("", changed.revision)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_file_record_a_release_cannot_read_is_refused_alone_and_an_old_shape_is_migrated() {
        let root = tempfile::tempdir().unwrap();
        let provider = FileProvider::new(root.path());
        write(
            root.path(),
            "operations.toml",
            "[operation.G.workspace]\nprovider = \"git\"\nbase = \"trunk\"\n\
             [operation.H.workspace]\nmystery = 1\n[operation.J]\nparent = \"H\"\n",
        );
        assert!(
            provider.load("").is_err(),
            "a running Station refuses the whole revision"
        );
        let loaded = provider
            .load_degraded("")
            .expect("the rest of the configuration loads");
        assert_eq!(
            loaded.roster.operation("G").unwrap().workspace.base,
            "trunk"
        );
        assert!(loaded.roster.operation("H").is_err());
        let refused: Vec<(&str, &str)> = loaded
            .refused
            .iter()
            .map(|record| (record.family.as_str(), record.key.as_str()))
            .collect();
        assert_eq!(
            refused,
            [("operation", "H"), ("operation", "J")],
            "its child goes with it"
        );
        assert!(
            loaded.refused[0].reason.contains("mystery"),
            "{:?}",
            loaded.refused
        );
        assert_eq!(loaded.migrated.len(), 1, "{:?}", loaded.migrated);
        assert_eq!(loaded.migrated[0].key, "G");

        // What cannot be repaired by leaving records out is still an error.
        write(
            root.path(),
            "agents.toml",
            "[agent.007]\nhandler = 3\n[agent.008]\nextends = \"nobody\"\n",
        );
        assert!(provider.load_degraded("").is_err());
    }

    #[test]
    fn the_old_codex_key_kind_is_refused_by_the_step_that_renames_it_and_stored_once_it_has_run() {
        let root = tempfile::tempdir().unwrap();
        let provider = FileProvider::new(root.path());
        let old = "# the team's keys
[pool.codex-team]
handler = \"codex\"
                   [pool.codex-team.account.carol]
kind = \"openai-api-key\"
                   [pool.codex-team.account.dave]
kind = \"codex-access-token\"
                   [secret.carol]
env = \"CAROL_KEY\"
[secret.dave]
env = \"DAVE_KEY\"
";
        write(root.path(), "loadouts.toml", old);
        // Read as it is stored, the old spelling is refused, naming the step.
        let refused = provider
            .load("")
            .expect_err("the old kind is not read")
            .to_string();
        assert!(refused.contains("codex-api-key-kind"), "{refused}");
        assert!(refused.contains("ai6 config migrate"), "{refused}");
        // The step renames it, once, and says where.
        let done = crate::directorates::m::config::steps::run_on_files(root.path()).unwrap();
        assert_eq!(done.len(), 1, "{done:?}");
        assert_eq!(done[0].step, "codex-api-key-kind");
        let text = fs::read_to_string(root.path().join("loadouts.toml")).unwrap();
        assert_eq!(text, old.replace("openai-api-key", "codex-api-key"));
        let loaded = provider.load("").expect("the stored pool loads");
        let pool = loaded
            .settings
            .loadouts
            .pool("codex-team")
            .expect("the pool");
        assert_eq!(
            pool.get("carol").map(crate::directorates::q::Account::kind),
            Some(crate::directorates::q::AccountKind::CodexApiKey)
        );
        assert!(loaded.migrated.is_empty(), "{:?}", loaded.migrated);
        // A second run changes nothing.
        assert!(
            crate::directorates::m::config::steps::run_on_files(root.path())
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            fs::read_to_string(root.path().join("loadouts.toml")).unwrap(),
            text
        );
        // A record that carries the old name again is refused again.
        write(root.path(), "loadouts.toml", old);
        assert!(provider.load("").is_err());
    }

    #[test]
    fn what_names_an_unreadable_operation_is_left_out_with_it_and_the_rest_works() {
        let root = tempfile::tempdir().unwrap();
        let provider = FileProvider::new(root.path());
        write(
            root.path(),
            "operations.toml",
            "[operation.G]\nroster = [\"007\"]\n\
             [operation.H.workspace]\nmystery = 1\n",
        );
        write(
            root.path(),
            "agents.toml",
            "[agent.007]\nhandler = \"mock-agent\"\n\
             [agent.008]\nhandler = \"mock-agent\"\n[agent.008.handler_settings]\nworkspace = \"H\"\n",
        );
        write(
            root.path(),
            "compartments.toml",
            "[compartment.ops]\ndescription = \"x\"\nactions = [\"mission.status\"]\n\
             covers = [{ operation = \"H\" }]\n\
             [compartment.fine]\ndescription = \"y\"\nactions = [\"mission.status\"]\n\
             covers = [{ operation = \"G\" }]\n",
        );
        write(
            root.path(),
            "charges.toml",
            "[charge.\"operation:H\"]\nagent = \"007\"\n",
        );
        assert!(
            provider.load("").is_err(),
            "a revision is still refused whole"
        );
        let loaded = provider
            .load_degraded("")
            .expect("the Station starts without them");
        let named: Vec<(&str, &str)> = loaded
            .refused
            .iter()
            .map(|record| (record.family.as_str(), record.key.as_str()))
            .collect();
        for expected in [
            ("operation", "H"),
            ("agent", "008"),
            ("compartment", "ops"),
            ("charge", "operation:H"),
        ] {
            assert!(named.contains(&expected), "{expected:?} in {named:?}");
        }
        assert!(
            !named.contains(&("compartment", "fine")),
            "a record that names a readable Operation stays: {named:?}"
        );
        assert!(loaded.roster.operation("G").is_ok());
        assert!(loaded.roster.operation("H").is_err());
        assert!(loaded.roster.agent(Some("G"), "007").is_ok());
        assert!(
            loaded
                .refused
                .iter()
                .any(|record| record.reason.contains("\"H\""))
        );
    }

    #[test]
    fn a_renamed_table_or_family_file_is_refused_by_name_and_never_ignored() {
        let root = tempfile::tempdir().unwrap();
        let provider = FileProvider::new(root.path());
        write(
            root.path(),
            "operations.toml",
            "[operation.G]\n[watch.\"operation:G\"]\nagent = \"007\"\n",
        );
        let refused = provider.load("").unwrap_err().to_string();
        assert!(refused.contains("`[watch]` is now `[charge]`"), "{refused}");

        let root = tempfile::tempdir().unwrap();
        write(
            root.path(),
            "watches.toml",
            "[watch.\"operation:G\"]\nagent = \"007\"\n",
        );
        let refused = FileProvider::new(root.path())
            .load("")
            .unwrap_err()
            .to_string();
        assert!(
            refused.contains("watches") && refused.contains("is now `charges`"),
            "{refused}"
        );

        let imported = crate::directorates::m::config::parse_document(
            Path::new("watches.toml"),
            None,
            "[watch.\"operation:G\"]\nagent = \"007\"\n",
        )
        .unwrap_err()
        .to_string();
        assert!(
            imported.contains("`[watch]` is now `[charge]`"),
            "{imported}"
        );
    }

    #[test]
    fn a_config_directory_lists_its_tables_and_takes_no_changes() {
        let root = tempfile::tempdir().unwrap();
        let provider = FileProvider::new(root.path());
        write(
            root.path(),
            "agents.toml",
            "[agent.007]\nhandler = \"mock-agent\"\npriority = 5\n\
             [role.case-officer]\npurpose = \"Runs it.\"\npolicy = \"Report.\"\n\
             [assistant]\nallow_elevated = true\n[assistant.shared.ops]\nrepo = \"/srv/ops.git\"\n",
        );
        let global = ConfigScope::Global;
        assert_eq!(
            provider
                .definitions(ConfigRecord::Assistant, &global)
                .unwrap()
                .records,
            [(
                ConfigRecord::SINGLETON_KEY.to_owned(),
                serde_json::json!({"allow_elevated": true, "shared": {"ops": {"repo": "/srv/ops.git"}}})
            )]
        );
        let agents = provider.definitions(ConfigRecord::Agent, &global).unwrap();
        assert_eq!(agents.revision, provider.revision("").unwrap());
        assert!(!agents.writable);
        assert_eq!(
            agents.records,
            [(
                "007".to_owned(),
                serde_json::json!({"handler": "mock-agent", "priority": 5})
            )]
        );
        let refused = provider
            .put(ConfigRecord::Agent, &global, "008", &serde_json::json!({}))
            .unwrap_err();
        assert_eq!(refused.kind(), RosterErrorKind::ReadOnly);
        let refused = provider
            .remove(ConfigRecord::Agent, &global, "007")
            .unwrap_err();
        assert_eq!(
            refused.kind(),
            RosterErrorKind::ReadOnly,
            "the gateway's edit; `remove_on_host` is the host's"
        );
    }

    #[test]
    fn what_names_a_record_is_found_wherever_it_is_and_not_by_a_program_of_that_name() {
        let root = tempfile::tempdir().unwrap();
        let provider = FileProvider::new(root.path());
        write(
            root.path(),
            "agents.toml",
            "[agent.claude]\nhandler = \"claude\"\nmodel = \"claude\"\n\
             [agent.008]\nhandler = \"mock-agent\"\npool = \"team\"\n\
             [agent.009]\nhandler = \"mock-agent\"\n",
        );
        write(
            root.path(),
            "loadouts.toml",
            "[pool.team]\nhandler = \"claude\"\n\
             [pool.team.account.alice]\nkind = \"anthropic-api-key\"\n\
             [secret.alice]\nenv = \"ALICE_KEY\"\n",
        );
        let own = root.path().join("stations").join("hq");
        write(&own, "operations.toml", "");
        write(&own, "theaters.toml", "");
        let global = ConfigScope::Global;
        let named = |record, key: &str| -> Vec<String> {
            super::super::references_to(&provider, record, &global, key)
                .unwrap()
                .iter()
                .map(ToString::to_string)
                .collect()
        };
        assert!(
            named(ConfigRecord::Agent, "claude").is_empty(),
            "`handler` and `model` name a program and a model, not this Agent"
        );
        assert_eq!(
            named(ConfigRecord::Pool, "team"),
            ["agent 008 (global): pool"],
            "a table's value"
        );
        assert_eq!(
            named(ConfigRecord::Secret, "alice"),
            ["pool team (global): account.alice"],
            "an account with no `secret` reads the one of its own name"
        );
        let missing = super::super::references_to(&provider, ConfigRecord::Pool, &global, "nobody");
        assert_eq!(missing.unwrap_err().kind(), RosterErrorKind::Invalid);
    }

    #[test]
    fn a_secret_is_named_only_where_a_record_takes_a_secret_s_name() {
        let root = tempfile::tempdir().unwrap();
        let provider = FileProvider::new(root.path());
        write(
            root.path(),
            "operations.toml",
            "[operation.G]\npath = \".\"\ndescription = \"token\"\n",
        );
        write(
            root.path(),
            "agents.toml",
            "[agent.007]\nroles = []\n[[agent.007.route]]\nhandler = \"claude\"\n\
             secrets = [\"llm\"]\n[agent.007.env]\ntoken = \"1\"\n",
        );
        write(
            root.path(),
            "loadouts.toml",
            "[loadout.007]\nsecrets = [\"forge\"]\n\
             [pool.team]\nhandler = \"claude\"\n\
             [pool.team.account.alice]\nkind = \"anthropic-api-key\"\nsecret = \"shared\"\n\
             [pool.team.account.path]\nkind = \"anthropic-api-key\"\nsecret = \"shared\"\n\
             [pool.login]\nhandler = \"claude\"\n\
             [pool.login.account.token]\nkind = \"harness-login\"\n\
             [secret.forge]\nenv = \"GH_TOKEN\"\n[secret.llm]\nenv = \"LLM_KEY\"\n\
             [secret.shared]\nenv = \"SHARED_KEY\"\n[secret.path]\nenv = \"PATH_KEY\"\n\
             [secret.token]\nenv = \"TOKEN_KEY\"\n",
        );
        let global = ConfigScope::Global;
        let named = |key: &str| -> Vec<String> {
            super::super::references_to(&provider, ConfigRecord::Secret, &global, key)
                .unwrap()
                .iter()
                .map(ToString::to_string)
                .collect()
        };
        assert_eq!(named("forge"), ["loadout 007 (global): secrets"]);
        assert_eq!(named("llm"), ["agent 007 (global): route.secrets"]);
        assert_eq!(
            named("shared"),
            [
                "pool team (global): account.alice.secret",
                "pool team (global): account.path.secret"
            ]
        );
        assert!(
            named("path").is_empty(),
            "an Operation's `path` and an account that reads another secret name nothing"
        );
        assert!(
            named("token").is_empty(),
            "a field, a value and an account that reads no secret are not references"
        );
    }

    #[test]
    fn a_table_s_neighbours_and_their_comments_stay_when_it_goes() {
        let text = "# top\n[agent.a]\nx = 1\n\n# about b\n[agent.b]\ny = 2\n[agent.b.env]\nZ = \"1\"\n\
                    # about c\n[agent.c]\nz = 3\n";
        let target = ["agent".to_owned(), "b".to_owned()];
        assert_eq!(
            without_toml_table(text, &target),
            "# top\n[agent.a]\nx = 1\n\n# about b\n# about c\n[agent.c]\nz = 3\n"
        );
        let quoted = "[agent.\"a.b\"]\nx = 1\n[agent.a]\ny = 2\n";
        assert_eq!(
            without_toml_table(quoted, &["agent".to_owned(), "a.b".to_owned()]),
            "[agent.a]\ny = 2\n"
        );
    }

    #[test]
    fn an_invalid_or_unresolvable_directory_is_an_error_not_a_roster() {
        let root = tempfile::tempdir().unwrap();
        let provider = FileProvider::new(root.path());
        let good = provider.load("").unwrap();
        write(
            root.path(),
            "operations.toml",
            "[operation.G]\non_blown = \"shrug\"\n",
        );
        let refused = provider.changes_since("", good.revision).unwrap_err();
        assert!(refused.to_string().contains("on_blown"), "{refused}");

        write(root.path(), "operations.toml", "");
        write(
            root.path(),
            "agents.toml",
            "[agent.008]\nextends = \"nobody\"\n",
        );
        let refused = provider.load("").unwrap_err();
        assert_eq!(refused.kind(), RosterErrorKind::Invalid);
        assert!(refused.to_string().contains("nobody"), "{refused}");

        write(root.path(), "agents.toml", "[agents.008]\n");
        let refused = provider.load("").unwrap_err();
        assert!(refused.to_string().contains("`agents`"), "{refused}");
    }

    #[test]
    fn two_files_of_one_family_are_invalid_and_name_both() {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "agents.toml", "");
        write(root.path(), "agents.json", "{}");
        let refused = FileProvider::new(root.path()).load("").unwrap_err();
        assert_eq!(refused.kind(), RosterErrorKind::Invalid);
        let text = refused.to_string();
        assert!(
            text.contains("agents.toml") && text.contains("agents.json"),
            "{text}"
        );
    }

    #[test]
    fn a_station_reads_its_own_records_over_the_global_ones() {
        let root = tempfile::tempdir().unwrap();
        write(
            root.path(),
            "theaters.toml",
            "[theater.box]\naccess = { ssh = { host = \"global.example\" } }\n",
        );
        let own = root.path().join("stations").join("a");
        write(
            &own,
            "theaters.yaml",
            "theater:\n  box:\n    access:\n      ssh:\n        host: a.example\n  extra:\n    access:\n      ssh:\n        host: extra.example\n",
        );
        let provider = FileProvider::new(root.path());
        let host = |station: &str, id: &str| {
            let snapshot = provider.load(station).unwrap();
            snapshot
                .settings
                .theaters
                .find(id)
                .map(|theater| format!("{:?}", theater.access))
        };
        assert!(host("a", "box").unwrap().contains("a.example"));
        assert!(host("a", "extra").is_some());
        assert!(host("b", "box").unwrap().contains("global.example"));
        assert!(host("b", "extra").is_none());
        assert_ne!(
            provider.revision("a").unwrap(),
            provider.revision("b").unwrap(),
            "a Station's own files are part of its revision"
        );

        write(
            &own,
            "agents.toml",
            "[agent.007]\nhandler = \"mock-agent\"\n",
        );
        let refused = provider.load("a").unwrap_err();
        assert!(refused.to_string().contains("global"), "{refused}");
        assert!(
            provider.load("b").is_ok(),
            "another Station is not affected"
        );
    }

    #[test]
    fn a_stations_ops_base_roots_relative_operation_paths_for_that_station_only() {
        let root = tempfile::tempdir().unwrap();
        let elsewhere = root.path().join("absolute");
        write(
            root.path(),
            "operations.toml",
            &format!(
                "[operation.G]
path = \"ops/g\"
workspace = {{ source = \"src/g\" }}
                 [operation.H]
path = {:?}
",
                elsewhere.to_string_lossy()
            ),
        );
        let base = root.path().join("outstation");
        write(
            &root.path().join("stations").join("win"),
            "station.toml",
            &format!(
                "[ops]
base = {:?}
",
                base.to_string_lossy()
            ),
        );
        let provider = FileProvider::new(root.path());
        let paths = |station: &str| {
            let roster = provider.load(station).unwrap().roster;
            let g = roster.operation("G").unwrap().clone();
            (
                g.path.unwrap(),
                g.workspace.source.unwrap(),
                roster.operation("H").unwrap().path.clone().unwrap(),
            )
        };
        let (path, source, absolute) = paths("win");
        assert_eq!(path, base.join("ops/g"));
        assert_eq!(source, base.join("src/g"));
        assert_eq!(absolute, elsewhere, "an absolute path is kept as written");
        let (path, source, _) = paths("other");
        assert_eq!(path, std::path::Path::new("ops/g"));
        assert_eq!(source, std::path::Path::new("src/g"));

        write(
            &root.path().join("stations").join("win"),
            "station.toml",
            "[ops]
base = \" \"
",
        );
        assert!(
            provider
                .load("win")
                .unwrap_err()
                .to_string()
                .contains("ops.base")
        );
    }
}
