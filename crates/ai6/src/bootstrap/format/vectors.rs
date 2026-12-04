//! The documents Outer Office's reader is held to.
//!
//! `clients/outer-office/test/fixtures/config_format_vectors.json` lists each document below with
//! what [`parse`] makes of it, or the words its refusal must hold, and Outer Office's own reader
//! (`lib/settings/config_format.dart`) must read the same list the same way. The fixture is
//! rewritten with `AI6_WRITE_FORMAT_VECTORS=1`; without it a test fails when the file is not what
//! this list and [`parse`] say.

use std::path::Path;

use serde::Serialize;

use super::parse;

/// A value a person could keep in a document, and what no refusal may repeat.
const PLANTED: &str = "pl4nted-s3cret-value";

/// From this crate's directory.
const FIXTURE: &str = "../../clients/outer-office/test/fixtures/config_format_vectors.json";

/// One document, named by the path a program would read it from.
struct Vector {
    name: &'static str,
    path: &'static str,
    text: String,
    /// `None` when it reads; else the words every refusal holds and the ones it never holds.
    refused: Option<(&'static [&'static str], &'static [&'static str])>,
}

fn reads(name: &'static str, path: &'static str, text: impl Into<String>) -> Vector {
    Vector {
        name,
        path,
        text: text.into(),
        refused: None,
    }
}

fn refused(
    name: &'static str,
    path: &'static str,
    text: impl Into<String>,
    contains: &'static [&'static str],
    excludes: &'static [&'static str],
) -> Vector {
    Vector {
        name,
        path,
        text: text.into(),
        refused: Some((contains, excludes)),
    }
}

const SYNTAX: &[&str] = &["line "];
const UNQUOTED: &[&str] = &[PLANTED];
const REPEATED: &[&str] = &["duplicate"];
const FORMATS: &[&str] = &["json", "toml", "yaml"];

fn vectors() -> Vec<Vector> {
    vec![
        // One document in each format.
        reads(
            "toml: tables, arrays and scalars",
            "a.toml",
            "name = \"G\"\ncount = 2\nratio = 1.5\nenabled = true\nlist = [\"a\", \"b\"]\n\n[inner]\ncolour = \"red\"\n\n[inner.deep]\nx = 1\n\n[[items]]\nid = \"one\"\n\n[[items]]\nid = \"two\"\n",
        ),
        reads(
            "json: tables, arrays and scalars",
            "a.json",
            r#"{"name": "G", "count": 2, "ratio": 1.5, "enabled": true, "list": ["a", "b"], "inner": {"colour": "red", "deep": {"x": 1}}, "items": [{"id": "one"}, {"id": "two"}]}"#,
        ),
        reads(
            "yaml: tables, arrays and scalars",
            "a.yaml",
            "name: G\ncount: 2\nratio: 1.5\nenabled: true\nlist: [a, b]\ninner:\n  colour: red\n  deep:\n    x: 1\nitems:\n  - id: one\n  - id: two\n",
        ),
        reads("toml: escapes", "a.toml", r#"a = "\u00e9\n\t\"q\"\\""#),
        reads("json: escapes", "a.json", r#"{"a": "\u00e9\n\t\"q\"\\"}"#),
        reads("yaml: escapes", "a.yaml", r#"a: "\u00e9\n\t\"q\"\\""#),
        // Nothing in the document.
        reads("toml: empty", "a.toml", ""),
        reads("yaml: empty", "a.yaml", ""),
        reads("yaml: a comment only", "a.yaml", "# only a comment\n"),
        reads("yaml: an empty table", "a.yaml", "{}\n"),
        reads("json: null is an empty table", "a.json", "null"),
        reads("json: an empty table", "a.json", "{}"),
        reads("cfg: empty", "a.cfg", ""),
        // A table keeps the order the document wrote it in.
        reads(
            "toml: key order",
            "a.toml",
            "zebra = 1\napple = 2\nmango = 3\n",
        ),
        reads(
            "json: key order",
            "a.json",
            r#"{"zebra": 1, "apple": 2, "mango": 3}"#,
        ),
        reads(
            "yaml: key order",
            "a.yaml",
            "zebra: 1\napple: 2\nmango: 3\n",
        ),
        // TOML.
        reads(
            "toml: numbers, strings and inline values",
            "a.toml",
            "a = 0x1f\nb = 1_000\nc = 1e3\nd = +1\ne = 1.0\nf = 0.1\ng = 'lit'\nh = []\ni = {}\nj = [1, [2, 3]]\nk = [{a = 1}, {b = 2}]\nl = \"\"\"\nx\ny\"\"\"\n",
        ),
        reads(
            "toml: quoted and bare keys",
            "a.toml",
            "\"quoted key\" = 1\n'lit' = 2\nbare-key_1 = 3\n",
        ),
        reads(
            "toml: a table defined after the one inside it",
            "a.toml",
            "[a.b]\nx = 1\n[a]\ny = 2\n",
        ),
        reads(
            "toml: a table inside an array of tables",
            "a.toml",
            "[[a]]\nb = 1\n[a.c]\nd = 2\n",
        ),
        // JSON.
        reads(
            "json: whole and fractional numbers",
            "a.json",
            r#"{"a": 1.0, "b": 1, "c": 1e2}"#,
        ),
        // YAML: a plain scalar has its type before the type reading it is asked.
        reads(
            "yaml: words that are booleans",
            "a.yaml",
            "a: yes\nb: n\nc: No\nd: on\ne: off\nf: y\ng: Y\nh: TRUE\ni: \"yes\"\n",
        ),
        reads(
            "yaml: numbers",
            "a.yaml",
            "a: 123\nb: 1.5\nc: 0x10\nd: 0o17\ne: 1e3\nf: +1\ng: 1_000\nh: 0b11\ni: .5\nj: -.5\nk: -1\n",
        ),
        reads(
            "yaml: text that is no number",
            "a.yaml",
            "a: 2024-01-01\nb: 12:30\nc: 1:2:3\nd: a:b\ne: x # c\nf: ''\n",
        ),
        reads("yaml: null", "a.yaml", "a: ~\nb: null\nc: Null\n"),
        reads(
            "yaml: tags",
            "a.yaml",
            "a: !!str 1\nb: !!int 5\nc: !!bool true\nd: !custom v\n",
        ),
        reads(
            "yaml: anchors, aliases and merge keys",
            "a.yaml",
            "a: &x {k: 1, m: 2}\nb: *x\nc:\n  <<: *x\n  m: 3\n  z: 4\n",
        ),
        reads(
            "yaml: block scalars",
            "a.yaml",
            "a: |\n  one\n  two\nb: >\n  folded\n  text\n",
        ),
        reads("yaml: a complex key", "a.yaml", "? complex\n: 1\n"),
        reads("yaml: keys that are not text", "a.yaml", "1: a\ntrue: b\n"),
        reads(
            "yaml: nested lists and tables",
            "a.yaml",
            "a:\n  - x\n  - y: 1\n    z: 2\n  - [1, 2]\nb: {}\nc: []\n",
        ),
        reads("yaml: an end marker", "a.yaml", "---\na: 1\n...\n"),
        // The extension settles the format; a .cfg file names it on its first line.
        reads("cfg: no first line is TOML", "a.cfg", "name = \"G\"\n"),
        reads(
            "cfg: a comment is no format",
            "a.cfg",
            "# plain comment\nname = 1\n",
        ),
        reads("cfg: #!toml", "a.cfg", "#!toml\nname = \"G\"\n"),
        reads("cfg: #!toml alone", "a.cfg", "#!toml"),
        reads("cfg: #!.TOML", "a.cfg", "#!.TOML\nname = \"G\"\n"),
        reads("cfg: a byte order mark", "a.cfg", "\u{feff}name = \"G\"\n"),
        reads(
            "cfg: a byte order mark before #!toml",
            "a.cfg",
            "\u{feff}#!toml\nname = \"G\"\n",
        ),
        reads("cfg: #!json", "a.cfg", "#!json\n{\"name\": \"G\"}\n"),
        reads("cfg: #!JSON", "a.cfg", "#!JSON\n{\"name\": \"G\"}"),
        reads(
            "cfg: #!json with CRLF",
            "a.cfg",
            "#!json\r\n{\"name\": \"G\"}\r\n",
        ),
        reads("cfg: #!yaml", "a.cfg", "#!yaml\nname: G\n"),
        reads("cfg: #!yaml alone", "a.cfg", "#!yaml\n"),
        reads("cfg: #!yml", "a.cfg", "#!yml\nname: G\n"),
        reads("cfg: #!.yaml", "a.cfg", "#!.yaml\nname: G\n"),
        reads(
            "cfg: spaces around the name",
            "a.cfg",
            "#!  yaml  \nname: G\n",
        ),
        reads(
            "cfg: the last word after a slash",
            "a.cfg",
            "#!/usr/bin/env yaml\nname: G\n",
        ),
        reads(
            "cfg: the last word after a backslash",
            "a.cfg",
            "#!C:\\tools\\yaml\nname: G\n",
        ),
        reads("cfg: %YAML", "a.cfg", "%YAML 1.2\n---\nname: G\n"),
        reads(
            "cfg: a byte order mark before %YAML",
            "a.cfg",
            "\u{feff}%YAML 1.2\n---\nname: G\n",
        ),
        reads("extension: upper case", "A.TOML", "name = \"G\"\n"),
        reads("extension: .yml in a directory", "dir/a.YML", "name: G\n"),
        reads(
            "extension: the last of several",
            "a.b.json",
            "{\"name\": \"G\"}",
        ),
        reads(
            "extension: a path with backslashes",
            "C:\\dir\\a.json",
            "{\"name\": \"G\"}",
        ),
        // Refused: the extension and the first line.
        refused(
            "extension: ini",
            "a.ini",
            "a = 1\n",
            &["cfg, toml, json, yaml, yml"],
            &[],
        ),
        refused(
            "extension: none",
            "ai6",
            "a = 1\n",
            &["cfg, toml, json, yaml, yml"],
            &[],
        ),
        refused(
            "extension: a dot file is all name",
            ".cfg",
            "a = 1\n",
            &["cfg, toml, json, yaml, yml"],
            &[],
        ),
        refused(
            "cfg: a first line naming no format",
            "a.cfg",
            "#!ini\nname = 1\n",
            FORMATS,
            &["ini"],
        ),
        refused(
            "cfg: only the last word names the format",
            "a.cfg",
            "#! yaml extra\nname: G\n",
            FORMATS,
            &["extra"],
        ),
        refused(
            "cfg: an empty #! line",
            "a.cfg",
            "#!\nname = 1\n",
            FORMATS,
            &[],
        ),
        refused(
            "extension: it settles it, over a first line",
            "a.json",
            "#!yaml\nname: G\n",
            SYNTAX,
            &[],
        ),
        refused(
            "cfg: nothing is guessed from the content",
            "a.cfg",
            "{\"name\": \"G\"}\n",
            SYNTAX,
            &[],
        ),
        // Refused: a syntax error says where, and never quotes the document.
        refused(
            "toml: an unclosed string",
            "a.toml",
            format!("key = \"{PLANTED}\n"),
            SYNTAX,
            UNQUOTED,
        ),
        refused(
            "toml: an unquoted string",
            "a.toml",
            format!("key = {PLANTED}\n"),
            SYNTAX,
            UNQUOTED,
        ),
        refused("toml: no value", "a.toml", "a = 1\nb = \n", SYNTAX, &[]),
        refused(
            "json: an unclosed string",
            "a.json",
            format!("{{\"key\": \"{PLANTED}\n"),
            SYNTAX,
            UNQUOTED,
        ),
        refused(
            "json: an unquoted string",
            "a.json",
            format!("{{\"key\": {PLANTED}}}\n"),
            SYNTAX,
            UNQUOTED,
        ),
        refused(
            "json: counts a removed first line",
            "a.cfg",
            "#!json\n{\n  \"a\": ?\n}\n",
            &["line 3"],
            &[],
        ),
        refused(
            "json: a document starting #!json and nothing else",
            "a.cfg",
            "#!json\n",
            SYNTAX,
            &[],
        ),
        refused("json: empty", "a.json", "", SYNTAX, &[]),
        refused(
            "json: a trailing comma",
            "a.json",
            "{\"a\": 1,}",
            SYNTAX,
            &[],
        ),
        refused("json: a comment", "a.json", "// c\n{\"a\": 1}", SYNTAX, &[]),
        refused(
            "json: text after the document",
            "a.json",
            "{\"a\": \"x\"} trailing",
            SYNTAX,
            &[],
        ),
        refused(
            "yaml: an unclosed string",
            "a.yaml",
            format!("key: \"{PLANTED}\n"),
            SYNTAX,
            UNQUOTED,
        ),
        refused(
            "yaml: an unclosed list",
            "a.yaml",
            format!("key: [{PLANTED}\n"),
            SYNTAX,
            UNQUOTED,
        ),
        refused(
            "yaml: an alias of nothing",
            "a.yaml",
            format!("key: *{PLANTED}\n"),
            SYNTAX,
            UNQUOTED,
        ),
        refused(
            "cfg: #!json counts a removed first line",
            "a.cfg",
            format!("#!json\n{{\"key\": {PLANTED}}}\n"),
            &["line 2"],
            UNQUOTED,
        ),
        refused(
            "cfg: #!yaml counts a removed first line",
            "a.cfg",
            format!("#!yaml\nkey: \"{PLANTED}\n"),
            &["line "],
            UNQUOTED,
        ),
        refused(
            "yaml: a tab in indentation",
            "a.yaml",
            "a:\n\tb: 1\n",
            SYNTAX,
            &[],
        ),
        refused(
            "yaml: an indent too far",
            "a.yaml",
            "a: 1\n  b: 2\n",
            SYNTAX,
            &[],
        ),
        refused(
            "yaml: a reserved indicator",
            "a.yaml",
            "a: @x\n",
            SYNTAX,
            &[],
        ),
        refused(
            "yaml: two documents",
            "a.yaml",
            "---\na: 1\n---\nb: 2\n",
            SYNTAX,
            &[],
        ),
        refused(
            "yaml: a directive and no document",
            "a.yaml",
            "%YAML 1.2\n",
            SYNTAX,
            &[],
        ),
        // Refused: a repeated key, in every format and one level down, never quoting its value.
        refused(
            "toml: a repeated key",
            "a.toml",
            format!("key = \"{PLANTED}\"\nkey = \"other\"\n"),
            REPEATED,
            UNQUOTED,
        ),
        refused(
            "toml: a repeated table",
            "a.toml",
            "[a]\nb = 1\n[a]\nc = 2\n",
            REPEATED,
            &[],
        ),
        refused(
            "toml: a table named like a key",
            "a.toml",
            "a = 1\n[a]\nb = 2\n",
            REPEATED,
            &[],
        ),
        refused(
            "toml: a repeated dotted key",
            "a.toml",
            "a.b = 1\na.b = 2\n",
            REPEATED,
            &[],
        ),
        refused(
            "json: a repeated key",
            "a.json",
            format!("{{\"key\": \"{PLANTED}\", \"key\": \"other\"}}"),
            REPEATED,
            UNQUOTED,
        ),
        refused(
            "json: a repeated key in a table",
            "a.json",
            "{\"a\": {\"b\": 1, \"b\": 2}}",
            REPEATED,
            &[],
        ),
        refused(
            "yaml: a repeated key",
            "a.yaml",
            format!("key: {PLANTED}\nkey: other\n"),
            REPEATED,
            UNQUOTED,
        ),
        refused(
            "yaml: a repeated key in a flow table",
            "a.yaml",
            "a: {b: 1, b: 2}\n",
            REPEATED,
            &[],
        ),
        // Refused: a number that is not one.
        refused(
            "yaml: infinity",
            "a.yaml",
            "a: .inf\n",
            &["not accepted"],
            &[],
        ),
        refused(
            "yaml: too large a float",
            "a.yaml",
            "a: 1e400\n",
            &["not accepted"],
            &[],
        ),
        refused("toml: infinity", "a.toml", "a = inf\n", &[], &[]),
        refused("toml: not a number", "a.toml", "a = nan\n", &[], &[]),
        refused("toml: too large a float", "a.toml", "a = 1e400\n", &[], &[]),
    ]
}

/// One vector as the fixture holds it.
#[derive(Serialize)]
struct Entry<'a> {
    name: &'a str,
    path: &'a str,
    text: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    document: Option<guatiao_serde::Serializable<'a>>,
    /// The keys of the document's table, in the order it wrote them.
    #[serde(skip_serializing_if = "Option::is_none")]
    keys: Option<Vec<&'a str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    refused: Option<Refusal<'a>>,
}

#[derive(Serialize)]
struct Refusal<'a> {
    contains: &'a [&'a str],
    excludes: &'a [&'a str],
}

/// The fixture: each vector with what `parse` made of it.
fn fixture() -> String {
    let vectors = vectors();
    let reads: Vec<_> = vectors
        .iter()
        .map(|vector| parse(Path::new(vector.path), &vector.text))
        .collect();
    let mut entries = Vec::new();
    for (vector, read) in vectors.iter().zip(&reads) {
        let mut entry = Entry {
            name: vector.name,
            path: vector.path,
            text: &vector.text,
            document: None,
            keys: None,
            refused: None,
        };
        match (vector.refused, read) {
            (None, Ok(value)) => {
                entry.document = Some(guatiao_serde::Serializable::from(value));
                entry.keys = Some(
                    <&guatiao::Map>::try_from(value)
                        .map(|map| map.into_iter().map(|entry| entry.key()).collect())
                        .unwrap_or_default(),
                );
            }
            (Some((contains, excludes)), Err(error)) => {
                let shown = format!("{error} {error:?}");
                for word in contains {
                    assert!(shown.contains(word), "{}: {word:?} in {shown}", vector.name);
                }
                for word in excludes {
                    assert!(
                        !shown.contains(word),
                        "{}: {word:?} not in {shown}",
                        vector.name
                    );
                }
                entry.refused = Some(Refusal { contains, excludes });
            }
            (None, Err(error)) => panic!("{} was refused: {error}", vector.name),
            (Some(_), Ok(_)) => panic!("{} was read", vector.name),
        }
        entries.push(entry);
    }
    let mut text = serde_json::to_string_pretty(&entries).unwrap();
    text.push('\n');
    text
}

#[test]
fn the_app_s_format_vectors_are_current() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(FIXTURE);
    let written = fixture();
    if std::env::var_os("AI6_WRITE_FORMAT_VECTORS").is_some() {
        std::fs::write(&path, &written).unwrap();
    }
    let held = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    assert!(
        held == written,
        "{} is not what bootstrap::format reads; run this test with AI6_WRITE_FORMAT_VECTORS=1",
        path.display()
    );
}

#[test]
fn the_same_document_reads_the_same_in_each_format() {
    let written = |name: &str| -> String {
        let all = vectors();
        let vector = all.iter().find(|vector| vector.name == name).unwrap();
        let value = parse(Path::new(vector.path), &vector.text).unwrap();
        serde_json::to_string(&guatiao_serde::Serializable::from(&value)).unwrap()
    };
    for names in [
        [
            "toml: tables, arrays and scalars",
            "json: tables, arrays and scalars",
            "yaml: tables, arrays and scalars",
        ],
        ["toml: escapes", "json: escapes", "yaml: escapes"],
        ["toml: key order", "json: key order", "yaml: key order"],
    ] {
        let read = names.map(written);
        assert_eq!(read[0], read[1], "{names:?}");
        assert_eq!(read[0], read[2], "{names:?}");
    }
}
