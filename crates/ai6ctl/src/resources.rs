//! `ai6ctl get|apply|edit|set|unset|delete|api-resources`: the records of the configuration
//! provider, managed through the gateway under the person's actions. A kind is a family's name
//! (`charge`, `agent`, `theater`), or its plural.

use std::collections::BTreeSet;
use std::io::{IsTerminal as _, Read as _, Write as _};
use std::path::{Path, PathBuf};

use ai6::bootstrap::format::{EXTENSIONS, Format};
use ai6::directorates::m::config::{document_tables, family_of_kind, parse_document};
use ai6::guatiao::schema::read::{FieldRef, Kind, SchemaRef};
use ai6::guatiao::schema::{SchemaDoc, inline_refs, vocab};
use ai6::guatiao::{Alloc, List, Map, TryAsMut, TryAsRef, Value};
use ai6::guatiao_serde::{Presentation, SerdeValue, Serializable, ValueSeed};
use clap::{Args, ValueEnum};
use reqwest::{Client, Method, StatusCode, Url};
use serde::de::{DeserializeOwned, DeserializeSeed};
use serde::{Deserialize, Serialize};

use crate::access::url;
use crate::plain;

/// How `get` and `edit` write a record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum Output {
    /// The `.cfg` format, which is TOML unless its first line names another.
    Cfg,
    /// TOML.
    Toml,
    /// JSON.
    Json,
    /// YAML.
    Yaml,
}

impl Output {
    fn format(self) -> Format {
        match self {
            Self::Cfg | Self::Toml => Format::Toml,
            Self::Json => Format::Json,
            Self::Yaml => Format::Yaml,
        }
    }
}

/// Which format a document is read as when `--format` names one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum Input {
    /// TOML.
    Toml,
    /// JSON.
    Json,
    /// YAML.
    Yaml,
}

impl Input {
    fn format(self) -> Format {
        match self {
            Self::Toml => Format::Toml,
            Self::Json => Format::Json,
            Self::Yaml => Format::Yaml,
        }
    }
}

/// Where a command acts.
#[derive(Debug, Args)]
pub(crate) struct Scope {
    /// Act on this Station's own records, for the kinds that have them (default: the global
    /// records every Station reads).
    #[arg(long, value_name = "ID")]
    station: Option<String>,
}

/// `ai6ctl get KIND [KEY] [FIELD]`.
#[derive(Debug, Args)]
pub(crate) struct Get {
    /// The kind of record: charge, agent, operation, ...; `ai6ctl api-resources` lists them.
    kind: String,
    /// One record's key; a kind with a single record is keyed `settings`.
    key: Option<String>,
    /// A field of that record, dotted for a nested table (`green_ink.kinds`).
    field: Option<String>,
    /// How to write what is printed.
    #[arg(short = 'o', long, value_enum, default_value = "cfg")]
    output: Output,
    /// Print each record's key and revision instead of its fields.
    #[arg(long)]
    revisions: bool,
    #[command(flatten)]
    scope: Scope,
}

/// `ai6ctl apply -f FILE|DIR|-`.
#[derive(Debug, Args)]
pub(crate) struct Apply {
    /// A document, or a directory of them (but `ai6.cfg`, the bootstrap), or `-` for standard
    /// input read as a `.cfg` is. A `.md` file is a Report document, imported as `ai6ctl reports
    /// import` does. Each other holds the tables of any kinds: `[charge.KEY]`,
    /// `[agent.KEY]`, `[assistant]`, ...
    #[arg(
        short = 'f',
        long = "filename",
        value_name = "FILE|DIR|-",
        required = true
    )]
    files: Vec<String>,
    /// Read every document as this format whatever its name or first line says.
    #[arg(long, value_enum)]
    format: Option<Input>,
    /// Check the documents against the stored records and say what would change; store nothing.
    /// There is no `--if-revision`: the records are stored together, not against one revision.
    #[arg(long)]
    dry_run: bool,
    /// Store though the records loosen what is in force, without asking.
    #[arg(short = 'y', long)]
    yes: bool,
    #[command(flatten)]
    scope: Scope,
}

/// `ai6ctl edit KIND KEY`.
#[derive(Debug, Args)]
pub(crate) struct Edit {
    /// The kind of record.
    kind: String,
    /// The record's key.
    key: String,
    /// How the record is written for the editor.
    #[arg(short = 'o', long, value_enum, default_value = "cfg")]
    output: Output,
    /// Refuse the save unless the record is at this revision (default: the one read).
    #[arg(long, value_name = "REVISION")]
    if_revision: Option<String>,
    /// Store though the record loosens what is in force, without asking.
    #[arg(short = 'y', long)]
    yes: bool,
    #[command(flatten)]
    scope: Scope,
}

/// `ai6ctl set KIND KEY field=value ...`.
#[derive(Debug, Args)]
pub(crate) struct Set {
    /// The kind of record.
    kind: String,
    /// The record's key; it is made when there is none.
    key: String,
    /// `field=value` pairs; the field is dotted for a nested table and the value is read as the
    /// field's type, a list as `a,b` or JSON.
    #[arg(required = true, value_name = "FIELD=VALUE")]
    assignments: Vec<String>,
    /// Refuse the change unless the record is at this revision (default: the one read).
    #[arg(long, value_name = "REVISION")]
    if_revision: Option<String>,
    /// Store though the record loosens what is in force, without asking.
    #[arg(short = 'y', long)]
    yes: bool,
    #[command(flatten)]
    scope: Scope,
}

/// `ai6ctl unset KIND KEY FIELD`.
#[derive(Debug, Args)]
pub(crate) struct Unset {
    /// The kind of record.
    kind: String,
    /// The record's key.
    key: String,
    /// The field to remove, dotted for a nested table; it then has its default.
    field: String,
    /// Refuse the change unless the record is at this revision (default: the one read).
    #[arg(long, value_name = "REVISION")]
    if_revision: Option<String>,
    /// Store though the record loosens what is in force, without asking.
    #[arg(short = 'y', long)]
    yes: bool,
    #[command(flatten)]
    scope: Scope,
}

/// `ai6ctl delete KIND KEY`.
#[derive(Debug, Args)]
pub(crate) struct Delete {
    /// The kind of record.
    kind: String,
    /// The record's key.
    key: String,
    /// Delete it though other records name it.
    #[arg(long)]
    force: bool,
    /// Refuse the deletion unless the record is at this revision.
    #[arg(long, value_name = "REVISION")]
    if_revision: Option<String>,
    #[command(flatten)]
    scope: Scope,
}

/// The gateway, as these commands reach it.
pub(crate) struct Gateway<'a> {
    client: &'a Client,
    server: &'a Url,
    token: &'a str,
}

// These views read the configuration routes while the gateway's roster module still uses
// JSON definitions at the storage seam. Only fields used by these commands are read here.
#[derive(Deserialize)]
struct Stored {
    key: String,
    #[serde(deserialize_with = "read_definition")]
    definition: SerdeValue,
    revision: String,
}

#[derive(Deserialize)]
struct Records {
    records: Vec<Stored>,
}

#[derive(Deserialize)]
struct RecordSchema {
    #[serde(deserialize_with = "read_schema")]
    schema: Option<SchemaDoc>,
}

fn read_schema<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<SchemaDoc>, D::Error> {
    let value = read_definition(de)?;
    if value.tag() == Ok(ai6::guatiao::value::types::Tag::GUATIAO_NULL) {
        return Ok(None);
    }
    SchemaDoc::from_value(&value)
        .map(Some)
        .map_err(serde::de::Error::custom)
}

fn read_definition<'de, D: serde::Deserializer<'de>>(de: D) -> Result<SerdeValue, D::Error> {
    // JSON strings that happen to look like data URIs are still configuration text.
    ValueSeed::with(Alloc::rust(), Presentation::default())
        .deserialize(de)
        .map(Into::into)
}

#[derive(Deserialize, Default)]
struct Refusal {
    refused: Option<String>,
    changed: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct Change {
    applied: Option<bool>,
    revision: Option<String>,
    #[serde(default)]
    weakened: Vec<String>,
}

#[derive(Serialize)]
struct ApplyRequest<'a> {
    records: Vec<ApplyRecord>,
    dry_run: bool,
    confirm: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    station: Option<&'a str>,
}

#[derive(Serialize)]
struct ApplyRecord {
    kind: String,
    key: String,
    definition: SerdeValue,
}

#[derive(Deserialize)]
struct AppliedRecord {
    change: String,
    key: String,
    kind: String,
}

#[derive(Deserialize)]
struct Applied {
    #[serde(flatten)]
    change: Change,
    records: Vec<AppliedRecord>,
}

#[derive(Deserialize)]
struct Resource {
    kind: String,
    route: String,
    resource: String,
    read: String,
    manage: String,
    allowed: Vec<String>,
    station_scoped: bool,
    singleton: bool,
    live: bool,
}

impl<'a> Gateway<'a> {
    pub(crate) fn new(client: &'a Client, server: &'a Url, token: &'a str) -> Self {
        Self {
            client,
            server,
            token,
        }
    }

    /// One request. A refusal comes back as the gateway's reason; `changed` and `refused` say
    /// what they are.
    async fn send<T: DeserializeOwned>(
        &self,
        method: Method,
        segments: &[&str],
        query: &[(&str, &str)],
        revision: Option<&str>,
        body: Option<&(impl Serialize + ?Sized)>,
    ) -> Result<T, String> {
        let mut address = url(self.server, segments)?;
        if !query.is_empty() {
            address.query_pairs_mut().extend_pairs(query);
        }
        let mut request = self.client.request(method, address).bearer_auth(self.token);
        if let Some(revision) = revision {
            request = request.header("if-match", format!("\"{revision}\""));
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request
            .send()
            .await
            .map_err(|error| crate::contact_failure(&error))?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if status.is_success() {
            return serde_json::from_slice(body.as_bytes())
                .map_err(|_| "Universal Exports sent an invalid configuration reply".to_owned());
        }
        let refusal: Refusal = serde_json::from_slice(body.as_bytes()).unwrap_or_default();
        if let Some(reason) = refusal.refused.as_deref() {
            return Err(format!("refused: {}", plain(reason)));
        }
        if status == StatusCode::CONFLICT
            && let Some(now) = refusal.changed.as_deref()
        {
            return Err(format!(
                "the record changed meanwhile and is at revision {}",
                plain(now)
            ));
        }
        if status == StatusCode::CONFLICT {
            return Err("the configuration provider takes no changes".to_owned());
        }
        // A refusal is the gateway's reason as text, or as an `error` field.
        let reason = refusal.error.as_deref().unwrap_or(body.trim());
        let reason = if reason.is_empty() {
            String::new()
        } else {
            format!(": {}", plain(reason))
        };
        Err(format!("Universal Exports returned HTTP {status}{reason}"))
    }

    /// The records of `kind`, by key.
    async fn list(&self, kind: &str, station: Option<&str>) -> Result<Vec<Stored>, String> {
        let query: Vec<(&str, &str)> = station.map(|id| ("station", id)).into_iter().collect();
        let listed: Records = self
            .send(Method::GET, &["roster", kind], &query, None, None::<&()>)
            .await?;
        Ok(listed.records)
    }

    /// The record schema, if the gateway serves one.
    async fn schema(&self, kind: &str) -> Result<Option<SchemaDoc>, String> {
        let answer: Result<RecordSchema, _> = self
            .send(
                Method::GET,
                &["roster", kind, "schema"],
                &[],
                None,
                None::<&()>,
            )
            .await;
        match answer {
            Ok(form) => Ok(form.schema),
            Err(reason) if reason.contains("HTTP 404") => Ok(None),
            Err(reason) => Err(reason),
        }
    }

    /// Stores one record over the one read (`revision`, `"0"`: none), and prints the new
    /// revision and what the record loosens.
    async fn put(
        &self,
        (kind, key): (&str, &str),
        station: Option<&str>,
        revision: &str,
        definition: SerdeValue,
        yes: bool,
    ) -> Result<(), String> {
        let mut query: Vec<(&str, &str)> = station.map(|id| ("station", id)).into_iter().collect();
        if yes {
            query.push(("confirm", "true"));
        }
        let mut changed: Change = self
            .send(
                Method::PUT,
                &["roster", kind, key],
                &query,
                Some(revision),
                Some(&definition),
            )
            .await?;
        // A record that loosens what is in force waits for a person to say so.
        if changed.applied == Some(false) {
            if !confirmed(&changed.weakened)? {
                return Err("nothing stored".to_owned());
            }
            query.push(("confirm", "true"));
            changed = self
                .send(
                    Method::PUT,
                    &["roster", kind, key],
                    &query,
                    Some(revision),
                    Some(&definition),
                )
                .await?;
        }
        println!("{}/{} configured", plain(kind), plain(key));
        print_change(&changed);
        Ok(())
    }
}

fn print_change(change: &Change) {
    if let Some(revision) = &change.revision {
        println!("revision\t{}", plain(revision));
    }
    print_weakenings(&change.weakened);
}

fn print_weakenings(weakened: &[String]) {
    for weakening in weakened {
        println!("weakening\t{}", plain(weakening));
    }
}

fn station_of(scope: &Scope) -> Option<&str> {
    scope.station.as_deref()
}

/// `value` written as `format`, a table for TOML.
fn written(format: Format, value: &impl Serialize) -> Result<String, String> {
    ai6::bootstrap::format::to_string(format, value).map_err(|error| error.to_string())
}

/// The record `key` of `kind` as a document the other commands read: `[kind.key]`.
fn document(
    kind: &str,
    records: impl IntoIterator<Item = (String, SerdeValue)>,
    format: Format,
) -> Result<String, String> {
    let record = family_of_kind(kind).ok_or_else(|| format!("{kind:?} is not a kind of record"))?;
    // The configuration crate still owns family layout, including plugin and singleton tables.
    let records = records
        .into_iter()
        .map(|(key, definition)| serde_json::to_value(definition).map(|value| (key, value)))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    written(format, &document_tables(record, records))
}

/// A value at a dotted path of a record.
fn at<'a>(definition: &'a Value, field: &str) -> Option<&'a Value> {
    field.split('.').try_fold(definition, |value, segment| {
        TryAsRef::<Map>::try_as_ref(value)?.get(segment)
    })
}

pub(crate) async fn get(gateway: &Gateway<'_>, command: Get) -> Result<(), String> {
    let mut records = gateway
        .list(&command.kind, station_of(&command.scope))
        .await?;
    let single = command.key.is_some();
    if let Some(key) = &command.key {
        records.retain(|stored| &stored.key == key);
        if records.is_empty() {
            return Err(format!("no {} record {}", plain(&command.kind), plain(key)));
        }
    }
    if command.revisions {
        for stored in &records {
            println!("{}\t{}", plain(&stored.key), plain(&stored.revision));
        }
        return Ok(());
    }
    if let (Some(field), Some(stored)) = (&command.field, records.first()) {
        use ai6::guatiao::value::types::Tag;

        let value = at(&stored.definition, field)
            .ok_or_else(|| format!("{} has no field {}", plain(&command.kind), plain(field)))?;
        if let Ok(text) = <&str>::try_from(value) {
            println!("{}", plain(text));
        } else if matches!(value.tag(), Ok(Tag::GUATIAO_BOOL | Tag::GUATIAO_NUMBER)) {
            let text = serde_json::to_string(&Serializable::from(value))
                .map_err(|error| error.to_string())?;
            println!("{text}");
        } else {
            let name = field.rsplit('.').next().unwrap_or(field);
            let mut table = Map::new();
            table.set(name, value.clone());
            print!(
                "{}",
                written(command.output.format(), &SerdeValue::new(table.into()))?
            );
        }
        return Ok(());
    }
    if command.field.is_some() {
        return Err("a field is read from one record: name its key".to_owned());
    }
    if records.is_empty() && !single {
        eprintln!("no {} records", plain(&command.kind));
        return Ok(());
    }
    print!(
        "{}",
        document(
            &command.kind,
            records
                .into_iter()
                .map(|stored| (stored.key, stored.definition)),
            command.output.format(),
        )?
    );
    Ok(())
}

/// What the argument `-f` names, read: a file, a directory's documents in name order, or
/// standard input.
fn read_documents(files: &[String], format: Option<Format>) -> Result<Vec<ApplyRecord>, String> {
    let mut found: Vec<ApplyRecord> = Vec::new();
    let mut add = |path: &Path, text: &str| -> Result<(), String> {
        for (record, key, definition) in
            parse_document(path, format, text).map_err(|error| error.to_string())?
        {
            let kind = record.name().to_owned();
            if found
                .iter()
                .any(|held| held.kind == kind && held.key == key)
            {
                return Err(format!("{kind} {key} is given by two documents"));
            }
            let definition =
                ai6::guatiao_serde::from_serde(&definition).map_err(|error| error.to_string())?;
            found.push(ApplyRecord {
                kind,
                key,
                definition: definition.into(),
            });
        }
        Ok(())
    };
    for file in files {
        if file == "-" {
            let mut text = String::new();
            std::io::stdin()
                .read_to_string(&mut text)
                .map_err(|error| format!("standard input: {error}"))?;
            add(Path::new("stdin.cfg"), &text)?;
            continue;
        }
        let path = PathBuf::from(file);
        let metadata =
            std::fs::metadata(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        let mut documents = Vec::new();
        if metadata.is_dir() {
            for entry in
                std::fs::read_dir(&path).map_err(|error| format!("{}: {error}", path.display()))?
            {
                let entry = entry.map_err(|error| format!("{}: {error}", path.display()))?;
                let inner = entry.path();
                let known = inner
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| {
                        EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str())
                    });
                // `ai6.cfg` is the bootstrap, which a directory of records may sit beside.
                let bootstrap = inner.file_stem().is_some_and(|stem| stem == "ai6");
                if known && !bootstrap && inner.is_file() {
                    documents.push(inner);
                }
            }
            documents.sort();
            if documents.is_empty() {
                return Err(format!(
                    "{} holds no {} document",
                    path.display(),
                    EXTENSIONS.join(", ")
                ));
            }
        } else {
            documents.push(path);
        }
        for document in documents {
            let text = std::fs::read_to_string(&document)
                .map_err(|error| format!("{}: {error}", document.display()))?;
            add(&document, &text)?;
        }
    }
    if found.is_empty() {
        return Err("the documents hold no records".to_owned());
    }
    Ok(found)
}

fn confirmed(weakened: &[String]) -> Result<bool, String> {
    print_weakenings(weakened);
    if !std::io::stdin().is_terminal() {
        return Err(
            "these records loosen what is in force; repeat with --yes to store them".to_owned(),
        );
    }
    print!("Store them? [y/N] ");
    std::io::stdout().flush().ok();
    let mut answer = String::new();
    std::io::stdin()
        .read_line(&mut answer)
        .map_err(|error| error.to_string())?;
    Ok(answer.trim().eq_ignore_ascii_case("y"))
}

/// The Markdown documents `files` name (a `.md` file, or the `.md` files of a directory): Reports,
/// which are imported rather than stored as configuration. A directory that holds only
/// those has no configuration in it.
fn split_markdown(files: &[String]) -> (Vec<PathBuf>, Vec<String>) {
    let (mut reports, mut records) = (Vec::new(), Vec::new());
    for file in files {
        let path = PathBuf::from(file);
        if path.is_file() && crate::reports::is_markdown(&path) {
            reports.push(path);
            continue;
        }
        if path.is_dir() {
            let inside =
                crate::reports::markdown_files(std::slice::from_ref(&path)).unwrap_or_default();
            let configuration = std::fs::read_dir(&path).is_ok_and(|entries| {
                entries.flatten().any(|entry| {
                    let inner = entry.path();
                    inner.is_file()
                        && inner.file_stem().is_none_or(|stem| stem != "ai6")
                        && inner
                            .extension()
                            .and_then(|extension| extension.to_str())
                            .is_some_and(|extension| {
                                EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str())
                            })
                })
            });
            reports.extend(inside);
            if !configuration {
                continue;
            }
        }
        records.push(file.clone());
    }
    (reports, records)
}

pub(crate) async fn apply(gateway: &Gateway<'_>, mut command: Apply) -> Result<(), String> {
    let (reports, records) = split_markdown(&command.files);
    if !reports.is_empty() {
        crate::reports::import_documents(
            gateway.client,
            gateway.server,
            gateway.token,
            &reports,
            command.dry_run,
        )
        .await?;
        if records.is_empty() {
            return Ok(());
        }
    }
    command.files = records;
    let mut request = ApplyRequest {
        records: read_documents(&command.files, command.format.map(Input::format))?,
        dry_run: command.dry_run,
        confirm: command.yes,
        station: station_of(&command.scope),
    };
    let mut answer: Applied = gateway
        .send(
            Method::POST,
            &["resources", "apply"],
            &[],
            None,
            Some(&request),
        )
        .await?;
    if answer.change.applied == Some(false) && !command.dry_run {
        if !confirmed(&answer.change.weakened)? {
            return Err("nothing stored".to_owned());
        }
        request.confirm = true;
        answer = gateway
            .send(
                Method::POST,
                &["resources", "apply"],
                &[],
                None,
                Some(&request),
            )
            .await?;
    }
    for record in &answer.records {
        let change = plain(&record.change);
        let verb = if command.dry_run {
            format!("would be {change}")
        } else {
            change
        };
        println!("{}/{} {verb}", plain(&record.kind), plain(&record.key));
    }
    if command.dry_run {
        print_weakenings(&answer.change.weakened);
        println!("dry run: nothing stored");
    } else {
        print_change(&answer.change);
    }
    Ok(())
}

pub(crate) async fn edit(gateway: &Gateway<'_>, command: Edit) -> Result<(), String> {
    let station = station_of(&command.scope);
    let record = family_of_kind(&command.kind)
        .ok_or_else(|| format!("{:?} is not a kind of record", command.kind))?;
    let stored = gateway
        .list(&command.kind, station)
        .await?
        .into_iter()
        .find(|stored| stored.key == command.key);
    let (original, revision) = match stored {
        Some(stored) => (stored.definition, stored.revision),
        None => (SerdeValue::new(Map::new().into()), "0".to_owned()),
    };
    let format = command.output.format();
    let text = document(
        &command.kind,
        [(command.key.clone(), original.clone())],
        format,
    )?;
    let extension = match format {
        Format::Json => "json",
        Format::Yaml => "yaml",
        _ => "cfg",
    };
    let path = std::env::temp_dir().join(format!(
        "ai6ctl-{}-{}.{extension}",
        std::process::id(),
        record.name()
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    file.write_all(text.as_bytes())
        .map_err(|error| format!("{}: {error}", path.display()))?;
    drop(file);
    let edited = run_editor(&path).and_then(|()| {
        std::fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))
    });
    let _ = std::fs::remove_file(&path);
    let edited = edited?;
    let mut records = parse_document(&path, None, &edited).map_err(|error| error.to_string())?;
    let Some((found, key, definition)) = records.pop().filter(|_| records.is_empty()) else {
        return Err(format!(
            "the saved document must hold exactly {}.{}",
            record.name(),
            plain(&command.key)
        ));
    };
    if found != record || key != command.key {
        return Err(format!(
            "the saved document must hold {}.{}, not {}.{}",
            record.name(),
            plain(&command.key),
            found.name(),
            plain(&key)
        ));
    }
    let definition: SerdeValue = ai6::guatiao_serde::from_serde(&definition)
        .map_err(|error| error.to_string())?
        .into();
    if serde_json::to_value(&definition).ok() == serde_json::to_value(&original).ok() {
        println!("{}/{} unchanged", record.name(), plain(&key));
        return Ok(());
    }
    gateway
        .put(
            (&command.kind, &key),
            station,
            command.if_revision.as_deref().unwrap_or(&revision),
            definition,
            command.yes,
        )
        .await
}

/// Runs `$EDITOR` (else `$VISUAL`) on `path`, as the command words it names.
fn run_editor(path: &Path) -> Result<(), String> {
    let editor = std::env::var("EDITOR")
        .or_else(|_| std::env::var("VISUAL"))
        .map_err(|_| "EDITOR names no editor".to_owned())?;
    let mut words = editor.split_whitespace();
    let program = words
        .next()
        .ok_or_else(|| "EDITOR names no editor".to_owned())?;
    let status = std::process::Command::new(program)
        .args(words)
        .arg(path)
        .status()
        .map_err(|error| format!("{program}: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{program} exited with {status}"))
    }
}

/// The schema node of a named property, after local references have been resolved.
fn property<'a>(node: SchemaRef<'a>, name: &str) -> Lookup<'a> {
    let mut missing = None;
    for alternative in alternatives(node) {
        match property(alternative, name) {
            Lookup::Found(found) => return Lookup::Found(found),
            Lookup::Free => return Lookup::Free,
            Lookup::Missing(fields) => missing = Some(fields),
        }
    }
    if let Some(field) = node.find(name) {
        return Lookup::Found(field.as_value());
    }
    let additional = keyword(node, vocab::ADDITIONAL_PROPERTIES);
    if let Some(schema) = additional.filter(|value| TryAsRef::<Map>::try_as_ref(*value).is_some()) {
        return Lookup::Found(schema);
    }
    if keyword(node, vocab::PROPERTIES).is_some() {
        return if additional.and_then(|value| bool::try_from(value).ok()) == Some(false) {
            let mut fields: Vec<_> = node.fields().map(|field| field.key()).collect();
            fields.sort_unstable();
            Lookup::Missing(fields)
        } else {
            Lookup::Free
        };
    }
    missing.map_or(Lookup::Free, Lookup::Missing)
}

fn keyword<'a>(node: SchemaRef<'a>, key: &str) -> Option<&'a Value> {
    TryAsRef::<Map>::try_as_ref(node.as_value())?.get(key)
}

fn alternatives(node: SchemaRef<'_>) -> impl Iterator<Item = SchemaRef<'_>> {
    [vocab::ANY_OF, vocab::ONE_OF, vocab::ALL_OF]
        .into_iter()
        .filter_map(move |key| keyword(node, key))
        .filter_map(|value| <&[Value]>::try_from(value).ok())
        .flatten()
        .filter_map(SchemaRef::new)
}

/// What a schema says of a field.
enum Lookup<'a> {
    Found(&'a Value),
    /// The schema allows any field here, or does not say.
    Free,
    /// The object has these fields and not this one.
    Missing(Vec<&'a str>),
}

/// The possible input spellings of a schema node.
fn types(node: SchemaRef<'_>, found: &mut BTreeSet<&'static str>) {
    let kind = FieldRef::new("", node.as_value()).map(|field| field.kind());
    let declared = match kind {
        Some(Kind::Bool) => Some("boolean"),
        Some(Kind::Int { .. }) => Some("integer"),
        Some(Kind::Float { .. }) => Some("number"),
        Some(Kind::Str { .. } | Kind::Bytes) => Some("string"),
        Some(Kind::List { .. } | Kind::Tuple(_)) => Some("array"),
        Some(Kind::Map(_) | Kind::MapOf(_)) => Some("object"),
        Some(Kind::Null) => Some("null"),
        _ => None,
    };
    found.extend(declared);
    // The raw type also matters for a typed enum and for a union declared via a type array.
    let names = keyword(node, vocab::TYPE).into_iter().flat_map(|value| {
        <&[Value]>::try_from(value).unwrap_or_else(|_| std::slice::from_ref(value))
    });
    for name in names.filter_map(|value| <&str>::try_from(value).ok()) {
        if let Some(name) = [
            "boolean", "integer", "number", "string", "array", "object", "null",
        ]
        .into_iter()
        .find(|known| *known == name)
        {
            found.insert(name);
        }
    }
    for alternative in alternatives(node) {
        types(alternative, found);
    }
    for listed in keyword(node, vocab::ENUM)
        .and_then(|value| <&[Value]>::try_from(value).ok())
        .into_iter()
        .flatten()
        .chain(keyword(node, vocab::CONST))
    {
        use ai6::guatiao::value::types::Tag;

        found.insert(match listed.tag() {
            Ok(Tag::GUATIAO_BOOL) => "boolean",
            Ok(Tag::GUATIAO_NUMBER) => "integer",
            _ => "string",
        });
    }
}

fn items(node: SchemaRef<'_>) -> Option<SchemaRef<'_>> {
    keyword(node, vocab::ITEMS)
        .and_then(SchemaRef::new)
        .or_else(|| alternatives(node).find_map(items))
}

fn json_input(text: &str) -> Result<SerdeValue, serde_json::Error> {
    let mut decoder = serde_json::Deserializer::from_slice(text.as_bytes());
    let value = read_definition(&mut decoder)?;
    decoder.end()?;
    Ok(value)
}

/// `text` as a value of the field `node` describes; `None` (no schema) guesses from the text.
fn parse_value(node: Option<SchemaRef<'_>>, text: &str) -> Result<Value, String> {
    let mut allowed = BTreeSet::new();
    if let Some(node) = node {
        types(node, &mut allowed);
    }
    let has = |name: &str| allowed.contains(name);
    let guess = allowed.is_empty();
    // With no schema to say, a JSON string forces text: "3" is the text 3.
    if guess && text.starts_with('"') {
        return serde_json::from_slice::<String>(text.as_bytes())
            .map(Value::from)
            .map_err(|_| "a quoted value is a JSON string".to_owned());
    }
    if (has("boolean") || guess) && (text == "true" || text == "false") {
        return Ok(Value::from(text == "true"));
    }
    // A guess keeps a codename like 007 as text: only a number written as it prints is one.
    if has("integer") || has("number") || guess {
        if let Ok(number) = text.parse::<i64>()
            && (!guess || number.to_string() == text)
        {
            return Ok(number.into());
        }
        if let Ok(number) = text.parse::<u64>()
            && (!guess || number.to_string() == text)
        {
            return Ok(number.into());
        }
    }
    if (has("number") || guess)
        && let Ok(number) = text.parse::<f64>()
        && number.is_finite()
        && (!guess || number.to_string() == text)
    {
        return Value::try_from(number).map_err(|error| error.to_string());
    }
    if has("array") || (guess && text.starts_with('[')) {
        if text.starts_with('[') {
            return json_input(text)
                .map(SerdeValue::into_inner)
                .map_err(|_| "a list is [..] JSON or a,b".to_owned());
        }
        let inner = node.and_then(items);
        return text
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(|part| parse_value(inner, part))
            .collect::<Result<List, _>>()
            .map(Value::from);
    }
    if has("object") || (guess && text.starts_with('{')) {
        let parsed = json_input(text).map_err(|_| "a table is given as JSON".to_owned())?;
        return if TryAsRef::<Map>::try_as_ref(&*parsed).is_some() {
            Ok(parsed.into_inner())
        } else {
            Err("a table is given as JSON".to_owned())
        };
    }
    if has("string") || guess {
        // A string field takes a quoted value as the string inside the quotes (TOML's basic
        // `"3"` or literal `'3'`), and any other text as it is.
        if has("string") {
            if text.starts_with('"')
                && let Ok(parsed) = serde_json::from_slice::<String>(text.as_bytes())
            {
                return Ok(Value::from(parsed));
            }
            if text.len() >= 2
                && text.starts_with('\'')
                && text.ends_with('\'')
                && !text[1..text.len() - 1].contains('\'')
            {
                return Ok(Value::from(text[1..text.len() - 1].to_owned()));
            }
        }
        return Ok(Value::from(text.to_owned()));
    }
    Err(format!(
        "takes {}",
        allowed.into_iter().collect::<Vec<_>>().join(" or ")
    ))
}

/// `value` as the field `path` of the record's schema takes it.
fn typed(root: Option<&Value>, path: &str, text: &str) -> Result<Value, String> {
    let mut node = root.and_then(SchemaRef::new);
    for segment in path.split('.') {
        node = match node {
            Some(parent) => match property(parent, segment) {
                Lookup::Found(child) => SchemaRef::new(child),
                Lookup::Free => None,
                Lookup::Missing(fields) => {
                    return Err(format!(
                        "no field {}; its fields are {}",
                        plain(segment),
                        fields.join(", ")
                    ));
                }
            },
            None => None,
        };
    }
    parse_value(node, text).map_err(|reason| format!("{}: {reason}", plain(path)))
}

fn put_path(definition: &mut Value, path: &str, value: Value) -> Result<(), String> {
    let mut table = definition;
    let mut segments = path.split('.').peekable();
    while let Some(segment) = segments.next() {
        let object = TryAsMut::<Map>::try_as_mut(table)
            .ok_or_else(|| format!("{} is not a table", plain(path)))?;
        if segments.peek().is_none() {
            object.set(segment, value);
            return Ok(());
        }
        if object.get(segment).is_none() {
            object.set(segment, Map::new());
        }
        table = object.get_mut(segment).expect("the table was just set");
    }
    Ok(())
}

fn remove_path(definition: &mut Value, path: &str) -> bool {
    let (parents, last) = path.rsplit_once('.').unwrap_or(("", path));
    let mut table = definition;
    if !parents.is_empty() {
        for segment in parents.split('.') {
            match TryAsMut::<Map>::try_as_mut(table).and_then(|map| map.get_mut(segment)) {
                Some(inner) => table = inner,
                None => return false,
            }
        }
    }
    TryAsMut::<Map>::try_as_mut(table).is_some_and(|object| object.remove(last).is_some())
}

/// The record `key` of `kind` and its revision (`"0"` and an empty table when there is none).
async fn stored(
    gateway: &Gateway<'_>,
    kind: &str,
    key: &str,
    station: Option<&str>,
) -> Result<Stored, String> {
    Ok(gateway
        .list(kind, station)
        .await?
        .into_iter()
        .find(|stored| stored.key == key)
        .map_or_else(
            || Stored {
                key: key.to_owned(),
                definition: SerdeValue::new(Map::new().into()),
                revision: "0".to_owned(),
            },
            |stored| stored,
        ))
}

pub(crate) async fn set(gateway: &Gateway<'_>, command: Set) -> Result<(), String> {
    let station = station_of(&command.scope);
    let schema = gateway
        .schema(&command.kind)
        .await?
        .map(|doc| doc.to_value().and_then(|schema| inline_refs(&schema)))
        .transpose()
        .map_err(|error| error.to_string())?;
    let mut held = stored(gateway, &command.kind, &command.key, station).await?;
    for assignment in &command.assignments {
        let (field, text) = assignment
            .split_once('=')
            .filter(|(field, _)| !field.is_empty())
            .ok_or_else(|| format!("{} is not field=value", plain(assignment)))?;
        let value = typed(schema.as_ref(), field, text)?;
        put_path(&mut held.definition, field, value)?;
    }
    gateway
        .put(
            (&command.kind, &command.key),
            station,
            command.if_revision.as_deref().unwrap_or(&held.revision),
            held.definition,
            command.yes,
        )
        .await
}

pub(crate) async fn unset(gateway: &Gateway<'_>, command: Unset) -> Result<(), String> {
    let station = station_of(&command.scope);
    let mut held = stored(gateway, &command.kind, &command.key, station).await?;
    if held.revision == "0" {
        return Err(format!(
            "no {} record {}",
            plain(&command.kind),
            plain(&command.key)
        ));
    }
    if !remove_path(&mut held.definition, &command.field) {
        return Err(format!(
            "{} {} does not set {}",
            plain(&command.kind),
            plain(&command.key),
            plain(&command.field)
        ));
    }
    gateway
        .put(
            (&command.kind, &command.key),
            station,
            command.if_revision.as_deref().unwrap_or(&held.revision),
            held.definition,
            command.yes,
        )
        .await
}

pub(crate) async fn delete(gateway: &Gateway<'_>, command: Delete) -> Result<(), String> {
    let mut query: Vec<(&str, &str)> = Vec::new();
    if let Some(station) = station_of(&command.scope) {
        query.push(("station", station));
    }
    if command.force {
        query.push(("force", "true"));
    }
    let changed: Change = gateway
        .send(
            Method::DELETE,
            &["roster", &command.kind, &command.key],
            &query,
            command.if_revision.as_deref(),
            None::<&()>,
        )
        .await?;
    println!("{}/{} deleted", plain(&command.kind), plain(&command.key));
    print_change(&changed);
    Ok(())
}

pub(crate) async fn api_resources(gateway: &Gateway<'_>) -> Result<(), String> {
    let listed: Vec<Resource> = gateway
        .send(Method::GET, &["resources"], &[], None, None::<&()>)
        .await?;
    println!("KIND\tROUTE\tREAD\tMANAGE\tRESOURCE\tSTATION\tSINGLETON\tLIVE\tALLOWED");
    for resource in listed {
        let allowed: Vec<String> = resource
            .allowed
            .iter()
            .map(|action| plain(action))
            .collect();
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            plain(&resource.kind),
            plain(&resource.route),
            plain(&resource.read),
            plain(&resource.manage),
            plain(&resource.resource),
            resource.station_scoped,
            resource.singleton,
            resource.live,
            allowed.join(","),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn schema() -> Value {
        let fixture = json!({
            "type": "object",
            "properties": {
                "agent": {"type": "string"},
                "count": {"type": "integer"},
                "ratio": {"type": "number"},
                "on": {"type": "boolean"},
                "limit": {"anyOf": [{"type": "integer"}, {"const": "none"}]},
                "names": {"type": "array", "items": {"type": "string"}},
                "sizes": {"type": "array", "items": {"$ref": "#/$defs/Size"}},
                "inner": {"$ref": "#/$defs/Inner"},
                "free": {"type": "object", "additionalProperties": {"type": "integer"}}
            },
            "additionalProperties": false,
            "$defs": {
                "Size": {"type": "integer"},
                "Inner": {"type": "object", "properties": {"kinds": {"type": "array", "items": {"type": "string"}}}, "additionalProperties": false}
            }
        });
        inline_refs(&ai6::guatiao_serde::from_serde(&fixture).unwrap()).unwrap()
    }

    #[test]
    fn a_value_is_read_as_the_type_its_field_declares() {
        let schema = schema();
        for (field, text, expected) in [
            ("agent", "007", json!("007")),
            ("count", "007", json!(7)),
            ("ratio", "0.5", json!(0.5)),
            ("on", "true", json!(true)),
            ("limit", "4", json!(4)),
            ("limit", "none", json!("none")),
            ("names", "a, b,c", json!(["a", "b", "c"])),
            ("names", "[\"a,b\"]", json!(["a,b"])),
            ("names", "", json!([])),
            ("sizes", "1,2", json!([1, 2])),
            ("inner.kinds", "x", json!(["x"])),
            ("free.a", "3", json!(3)),
        ] {
            assert_eq!(
                serde_json::to_value(Serializable::from(
                    &typed(Some(&schema), field, text).unwrap()
                ))
                .unwrap(),
                expected,
                "{field}={text}"
            );
        }
        for (field, text, reason) in [
            ("count", "many", "takes integer"),
            ("on", "yes", "takes boolean"),
            ("nope", "1", "no field nope; its fields are "),
            ("inner.nope", "1", "no field nope; its fields are kinds"),
        ] {
            let error = typed(Some(&schema), field, text).unwrap_err();
            assert!(error.contains(reason), "{field}={text}: {error}");
        }
    }

    #[test]
    fn with_no_schema_a_number_as_written_is_a_number_and_a_codename_is_text() {
        for (text, expected) in [
            ("4", json!(4)),
            ("007", json!("007")),
            ("true", json!(true)),
            ("1.5", json!(1.5)),
            ("nan", json!("nan")),
            ("\"3\"", json!("3")),
            ("a b", json!("a b")),
            ("[1, 2]", json!([1, 2])),
            ("{\"a\": 1}", json!({"a": 1})),
        ] {
            assert_eq!(
                serde_json::to_value(Serializable::from(&typed(None, "x.y", text).unwrap()))
                    .unwrap(),
                expected,
                "{text}"
            );
        }
    }

    #[test]
    fn fields_are_set_and_removed_by_their_dotted_path() {
        let mut record = json_input(r#"{"a": {"b": 1}, "c": 2}"#).unwrap();
        put_path(&mut record, "a.d.e", 3.into()).unwrap();
        put_path(&mut record, "c", 4.into()).unwrap();
        assert_eq!(
            serde_json::to_value(&record).unwrap(),
            json!({"a": {"b": 1, "d": {"e": 3}}, "c": 4})
        );
        assert!(put_path(&mut record, "c.x", 1.into()).is_err());
        assert!(remove_path(&mut record, "a.d.e"));
        assert!(!remove_path(&mut record, "a.d.e"));
        assert!(!remove_path(&mut record, "z.y"));
        assert!(remove_path(&mut record, "c"));
        assert_eq!(
            serde_json::to_value(&record).unwrap(),
            json!({"a": {"b": 1, "d": {}}})
        );
    }

    /// What `ai6ctl get` writes for stored records, in each output format, and what `apply`
    /// reads back from it.
    #[test]
    fn records_are_written_as_the_recorded_documents_and_read_back() {
        let record = |value: serde_json::Value| json_input(&value.to_string()).unwrap();
        let records = || {
            vec![
                (
                    "007".to_owned(),
                    record(
                        json!({"handler": "mock-agent", "priority": 5, "roles": ["a", "b"],
                           "handler_settings": {"model": "m", "nested": {"z": 1.5, "a": [1, 2]}}}),
                    ),
                ),
                (
                    "008".to_owned(),
                    record(json!({"extends": "007", "name": "Ünï"})),
                ),
            ]
        };
        let mut all = String::new();
        for (name, format) in [
            ("toml", Format::Toml),
            ("json", Format::Json),
            ("yaml", Format::Yaml),
        ] {
            let text = document("agent", records(), format).unwrap();
            all.push_str(&format!("### {name}\n{text}"));
            let read = parse_document(Path::new("out"), Some(format), &text).unwrap();
            assert_eq!(read.len(), 2, "{name}");
            assert_eq!(
                read[0].2,
                serde_json::to_value(&records()[0].1).unwrap(),
                "{name}"
            );
        }
        let one = document(
            "assistant",
            [("settings".to_owned(), record(json!({"agent": "m"})))],
            Format::Toml,
        );
        all.push_str(&format!("### assistant\n{}", one.unwrap()));
        assert_eq!(all, RECORDED_DOCUMENTS);
    }

    const RECORDED_DOCUMENTS: &str = r#"### toml
[agent.007]
handler = "mock-agent"
priority = 5
roles = [
    "a",
    "b",
]

[agent.007.handler_settings]
model = "m"

[agent.007.handler_settings.nested]
z = 1.5
a = [
    1,
    2,
]

[agent.008]
extends = "007"
name = "Ünï"
### json
{
  "agent": {
    "007": {
      "handler": "mock-agent",
      "priority": 5,
      "roles": [
        "a",
        "b"
      ],
      "handler_settings": {
        "model": "m",
        "nested": {
          "z": 1.5,
          "a": [
            1,
            2
          ]
        }
      }
    },
    "008": {
      "extends": "007",
      "name": "Ünï"
    }
  }
}
### yaml
agent:
  "007":
    handler: mock-agent
    priority: 5
    roles:
    - a
    - b
    handler_settings:
      model: m
      nested:
        z: 1.5
        a:
        - 1
        - 2
  "008":
    extends: "007"
    name: Ünï
### assistant
[assistant]
agent = "m"
"#;
}
