//! Fixed outputs of the config storage layer, recorded from the code as it was before the layer's
//! records stopped being `serde_json::Value`: the JSON a document parses to, the family files
//! written back, the digest of each family (which hashes the records' JSON text) and what a file
//! provider and a SQL provider read from the same records.
//!
//! The expected texts are the files in `fixtures/`. A run with `AI6_BLESS_FIXTURES` set rewrites
//! them instead of comparing, so a deliberate format change shows up as a diff of those files.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use super::*;

/// One document with a record in every family, in the shapes the families take (tables, a
/// singleton, a whole-file family, `[[library]]` entries), with numbers, nesting, arrays,
/// non-ASCII text and keys that sort differently from how they are written.
pub(super) const DOCUMENT: &str = r#"
[roster]
max_depth = 4

[registry]
zeta = 1
alpha = 2

[operation.G]
roster = ["008", "007"]
name = "Ünïcode op"
[operation.G.workspace]
provider = "git"
[operation.G.workspace.settings]
isolate = true
base = "trunk"
checkpoint_secs = 300

[agent."007"]
handler = "mock-agent"
roles = ["case-officer"]
priority = 5
[agent."007".handler_settings]
model = "m"
effort = "high"
[agent."007".handler_settings.nested]
b = 1.5
a = [1, 2, 3]

[role.case-officer]
purpose = "Runs a Mission."
policy = "Report to M. {{fragment.house}}"

[fragment.house]
text = "House style."

[assistant]
agent = "moneypenny"

[cover.house]
description = "House style."
trailers = ["Assisted-by"]

[theater.shed]
provider = "native"
[theater.shed.settings]
root = "/work"

[loadout."007"]
mcp = ["files"]

[sandbox.tight]
network = false

[mcp.files]
command = "mcp-files"
args = ["--root", "/work"]

[overlay.base]
source = "https://example.invalid/overlay.git"

[secret.token]
provider = "vault"
name = "api-token"

[secret_provider.vault]
provider = "system"
[secret_provider.vault.settings]
service = "ai6"

[pool.main]
[pool.main.account.work]
kind = "openai-api-key"
secret = "token"

[cables]
[cables.limits]
channels = 8

[[library]]
file = "provider-a.so"
sha256 = "00"

[[library]]
file = "provider-b.so"

[station]
bind = "127.0.0.1:0"
[station.providers.pty]
shell = "sh"

[tls]
min_version = "1.3"

[access]
chief = "me"
[[access.rule]]
role = "reader"

[operation_access.G]
[operation_access.G.role.reader]
may = ["read"]

[unex]
listen = "127.0.0.1:0"

[compartment.north]
operations = ["G"]

[review.house]
reviewers = 2

[charge."operation:G"]
every = "1h"
"#;

pub(super) fn expected(name: &str, actual: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/directorates/m/config/fixtures")
        .join(name);
    if std::env::var_os("AI6_BLESS_FIXTURES").is_some() {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, actual).unwrap();
        return;
    }
    let held = fs::read_to_string(&path).unwrap_or_else(|failure| {
        panic!(
            "{}: {failure}; run with AI6_BLESS_FIXTURES=1",
            path.display()
        )
    });
    assert_eq!(held, actual, "{name} differs from the recorded output");
}

pub(super) fn records() -> Vec<(ConfigRecord, String, StoredRecord)> {
    parse_document(Path::new("fixed.toml"), None, DOCUMENT).expect("the fixed document parses")
}

pub(super) fn layer() -> Layer {
    let mut layer = Layer::new();
    for (record, key, definition) in records() {
        layer.entry(record).or_default().insert(key, definition);
    }
    layer
}

pub(super) fn digests(layer: &Layer) -> String {
    let mut text = String::new();
    for record in ConfigRecord::ALL {
        let digest = fingerprint(layer, record);
        let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        writeln!(text, "{record} {hex}").unwrap();
    }
    text
}

/// Every family's records as a family file's text in `format`.
fn family_texts(format: crate::bootstrap::format::Format) -> String {
    let mut text = String::new();
    for record in ConfigRecord::ALL {
        let records: Vec<_> = records()
            .into_iter()
            .filter(|(family, ..)| *family == record)
            .map(|(_, key, definition)| (key, definition))
            .collect();
        let tables = document_tables(record, records);
        writeln!(text, "### {record}").unwrap();
        text.push_str(
            &crate::bootstrap::format::to_string(format, &tables).expect("a family writes"),
        );
    }
    text
}

#[test]
fn the_fixed_document_parses_to_the_recorded_records() {
    let mut text = String::new();
    for (record, key, definition) in records() {
        writeln!(text, "{record}\t{key}\t{definition}").unwrap();
    }
    expected("document_records.txt", &text);
}

#[test]
fn a_family_is_written_as_the_recorded_document_text() {
    use crate::bootstrap::format::Format;
    expected("family_files.toml.txt", &family_texts(Format::Toml));
    expected("family_files.json.txt", &family_texts(Format::Json));
    expected("family_files.yaml.txt", &family_texts(Format::Yaml));
}

#[test]
fn the_fingerprints_of_the_fixed_layer_are_the_recorded_digests() {
    expected("fingerprints.txt", &digests(&layer()));
}

#[test]
fn a_directory_of_the_written_family_files_reads_as_the_same_layer() {
    use crate::bootstrap::format::Format;
    let root = tempfile::tempdir().unwrap();
    let mut files: BTreeMap<&str, Map> = BTreeMap::new();
    for record in ConfigRecord::ALL {
        let records: Vec<_> = records()
            .into_iter()
            .filter(|(family, ..)| *family == record)
            .map(|(_, key, definition)| (key, definition))
            .collect();
        let tables = document_tables(record, records);
        let file = files.entry(record.file()).or_default();
        for entry in tables.map().into_iter().flat_map(Map::iter) {
            file.set(entry.key(), entry.value().clone());
        }
    }
    for (stem, document) in files {
        let document = StoredRecord::from_value(&document.into()).unwrap();
        let text = crate::bootstrap::format::to_string(Format::Toml, &document).unwrap();
        fs::write(root.path().join(format!("{stem}.toml")), text).unwrap();
    }
    let read = FileProvider::new(root.path())
        .definitions(ConfigRecord::Agent, &ConfigScope::Global)
        .unwrap();
    assert_eq!(read.records.len(), 1);
    let mut text = String::new();
    for record in ConfigRecord::ALL {
        for (key, definition) in FileProvider::new(root.path())
            .definitions(record, &ConfigScope::Global)
            .unwrap()
            .records
        {
            writeln!(text, "{record}\t{key}\t{definition}").unwrap();
        }
    }
    expected("file_definitions.txt", &text);
}
