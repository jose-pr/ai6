//! Outer Office's models of what the gateway serves, written from the guatiao schemas of the shapes
//! in [`crate::wire`]: `clients/outer-office/lib/wire/*.g.dart`, one file for the board, one for
//! Missions and one for Stations.
//!
//! A shape's object is a Dart class with a `fromJson`; an object inside it is a class of its own,
//! named for the one that holds it and the field. A schema that says nothing of a value's kind
//! (a type whose JSON is its own crate's to define) is held as the decoded `Object?`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde_json::{Map, Value};

use super::json_of;
use crate::wire::{BoardMission, BoardOperation, BoardQueueEntry, BoardRun, StationBoard};

/// Where the models are written, from the repository's root.
pub const DIR: &str = "clients/outer-office/lib/wire";

/// One generated file: its name, what it describes, and the shapes it holds.
struct File {
    name: &'static str,
    about: &'static str,
    shapes: Vec<(&'static str, Value)>,
    board_models: bool,
}

fn board_shapes() -> Vec<(&'static str, Value)> {
    vec![
        ("BoardRun", json_of::<BoardRun>()),
        ("BoardOperation", json_of::<BoardOperation>()),
        ("BoardQueueEntry", json_of::<BoardQueueEntry>()),
    ]
}

fn files() -> Vec<File> {
    vec![
        File {
            name: "board.g.dart",
            board_models: false,
            about: "the board: Runs, the Operation tree and each Station's queue",
            shapes: board_shapes(),
        },
        File {
            name: "mission.g.dart",
            board_models: true,
            about: "Missions: the brief, each run, usage and where an unstarted Mission stands",
            shapes: vec![("BoardMission", json_of::<BoardMission>())],
        },
        File {
            name: "station.g.dart",
            board_models: true,
            about: "Stations: the board of Stations, their Theaters, health and settings reports",
            shapes: vec![("StationBoard", json_of::<StationBoard>())],
        },
    ]
}

/// Every generated file: its path from the repository's root and what it should hold.
///
/// # Errors
///
/// When a shape has no schema.
pub fn generated() -> Result<Vec<(String, String)>, String> {
    files()
        .into_iter()
        .map(|file| {
            let mut out = format!(
                "// Generated from the shapes in crates/ai6/src/wire.rs, which describe {}; a test there\n\
                 // fails when it differs. To write it: cargo run -p ai6 --features cli --example settings_reference\n\
                 // dart format off\n",
                file.about
            );
            let mut emitted = BTreeMap::new();
            if file.board_models {
                out.push_str("\nimport 'board.g.dart';\n");
                emitted.extend(board_shapes().into_iter().map(|(name, schema)| (format!("Wire{name}"), schema)));
            }
            for (name, schema) in &file.shapes {
                if schema.is_null() {
                    return Err(format!("{name} has no schema"));
                }
                class(&mut out, &mut emitted, &format!("Wire{name}"), schema)?;
            }
            Ok((format!("{DIR}/{}", file.name), out))
        })
        .collect()
}

/// A field's schema without its `null`: whether it may be null, and what it holds.
fn strip(node: &Value) -> (bool, Value) {
    if let Some(kinds) = node.get("type").and_then(Value::as_array) {
        let present: Vec<&Value> = kinds.iter().filter(|kind| *kind != "null").collect();
        let nullable = present.len() != kinds.len();
        let mut core = node.clone();
        if let (Some(object), [only]) = (core.as_object_mut(), present.as_slice()) {
            object.insert("type".to_owned(), (*only).clone());
        } else if let Some(object) = core.as_object_mut() {
            object.remove("type");
        }
        return (nullable, core);
    }
    if let Some(arms) = node.get("anyOf").and_then(Value::as_array) {
        let present: Vec<&Value> = arms.iter().filter(|arm| arm["type"] != "null").collect();
        let nullable = present.len() != arms.len();
        return match present.as_slice() {
            [only] => {
                let (inner, core) = strip(only);
                (nullable || inner, core)
            }
            _ => {
                let mut core = node.clone();
                core["anyOf"] = Value::Array(present.into_iter().cloned().collect());
                (nullable, core)
            }
        };
    }
    (false, node.clone())
}

fn kind_of(core: &Value) -> Option<&str> {
    core.get("type").and_then(Value::as_str)
}

fn camel(key: &str) -> String {
    let mut name = String::new();
    for (at, word) in key.split('_').enumerate() {
        let mut letters = word.chars();
        match (at, letters.next()) {
            (0, first) => name.extend(first),
            (_, first) => name.extend(first.map(|letter| letter.to_ascii_uppercase())),
        }
        name.push_str(letters.as_str());
    }
    const RESERVED: [&str; 16] = [
        "class", "default", "in", "is", "new", "null", "this", "var", "void", "with", "do", "if",
        "for", "switch", "case", "enum",
    ];
    if RESERVED.contains(&name.as_str()) {
        name.push_str("Value");
    }
    name
}

fn pascal(key: &str) -> String {
    let name = camel(key);
    let mut letters = name.chars();
    letters
        .next()
        .map(|first| first.to_ascii_uppercase().to_string() + letters.as_str())
        .unwrap_or_default()
}

/// `text` as doc comment lines at `indent`.
fn docs(out: &mut String, indent: &str, text: &str) {
    for line in text.lines() {
        let _ = writeln!(out, "{indent}/// {}", line.trim_end());
    }
}

/// The Dart type of a value of `core` and the expression that reads it from `expr`, a decoded
/// JSON value that is not null. An object becomes the class `owner` + `field` names.
fn decode(
    out: &mut String,
    emitted: &mut BTreeMap<String, Value>,
    core: &Value,
    expr: &str,
    class: &str,
    depth: usize,
) -> Result<(String, String), String> {
    Ok(match kind_of(core) {
        Some("string") => ("String".to_owned(), format!("{expr} as String")),
        Some("boolean") => ("bool".to_owned(), format!("{expr} as bool")),
        Some("integer") => ("int".to_owned(), format!("({expr} as num).toInt()")),
        Some("number") => ("double".to_owned(), format!("({expr} as num).toDouble()")),
        Some("array") => {
            let items = core.get("items").cloned().unwrap_or(Value::Null);
            let (_, item) = strip(&items);
            let name = format!("item{depth}");
            let (ty, read) = decode(out, emitted, &item, &name, class, depth + 1)?;
            (
                format!("List<{ty}>"),
                format!("[for (final {name} in {expr} as List<dynamic>) {read}]"),
            )
        }
        Some("object") => {
            if let Some(values) = core.get("additionalProperties").filter(|v| v.is_object()) {
                let (_, value) = strip(values);
                let (ty, read) = decode(out, emitted, &value, "entry.value", class, depth + 1)?;
                (
                    format!("Map<String, {ty}>"),
                    format!(
                        "{{for (final entry in ({expr} as Map<String, dynamic>).entries) entry.key: {read}}}"
                    ),
                )
            } else {
                class_of(out, emitted, class, core)?;
                (
                    class.to_owned(),
                    format!("{class}.fromJson({expr} as Map<String, dynamic>)"),
                )
            }
        }
        _ => {
            if let Some(object) = external_variants(core) {
                class_of(out, emitted, class, &object)?;
                (
                    class.to_owned(),
                    format!(
                        "{class}.fromJson(switch ({expr}) {{ final Map<String, dynamic> object => object, _ => const {{}} }})"
                    ),
                )
            } else {
                ("Object?".to_owned(), expr.to_owned())
            }
        }
    })
}

/// An externally tagged choice is a string for a unit variant and an object with one
/// variant key for a payload. Its Dart view has an optional property for each payload.
fn external_variants(core: &Value) -> Option<Value> {
    let arms = core.get("anyOf")?.as_array()?;
    let mut properties = Map::new();
    for arm in arms {
        if kind_of(arm) == Some("string") && arm.get("enum").is_some() {
            continue;
        }
        let fields = arm.get("properties")?.as_object()?;
        if fields.len() != 1 || arm.get("required")?.as_array()?.len() != 1 {
            return None;
        }
        let (key, field) = fields.iter().next()?;
        if arm["required"][0].as_str() != Some(key)
            || properties.insert(key.clone(), field.clone()).is_some()
        {
            return None;
        }
    }
    (!properties.is_empty()).then(|| {
        serde_json::json!({
            "type": "object",
            "properties": properties,
        })
    })
}

fn class_of(
    out: &mut String,
    emitted: &mut BTreeMap<String, Value>,
    name: &str,
    node: &Value,
) -> Result<(), String> {
    if emitted.contains_key(name) {
        return Ok(());
    }
    // These are inline schemas without references. Field metadata describes the use of
    // the object, so compare its properties and required keys to reuse the same model.
    if let Some((other, _)) = emitted.iter().find(|(_, schema)| {
        schema.get("properties") == node.get("properties")
            && schema.get("required") == node.get("required")
    }) {
        let _ = writeln!(out, "\ntypedef {name} = {other};");
        emitted.insert(name.to_owned(), node.clone());
        return Ok(());
    }
    class(out, emitted, name, node)
}

/// The class of an object's schema, and the classes of the objects inside it.
fn class(
    out: &mut String,
    emitted: &mut BTreeMap<String, Value>,
    name: &str,
    node: &Value,
) -> Result<(), String> {
    let (_, node) = strip(node);
    emitted.insert(name.to_owned(), node.clone());
    let properties = node
        .get("properties")
        .and_then(Value::as_object)
        .ok_or_else(|| format!("{name} is not an object with properties"))?;
    let required: BTreeSet<&str> = node
        .get("required")
        .and_then(Value::as_array)
        .map(|keys| keys.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut nested = String::new();
    let mut params = String::new();
    let mut fields = String::new();
    let mut reads = String::new();
    for (key, field) in properties {
        let (nullable, core) = strip(field);
        let dart = camel(key);
        let class_name = format!("{name}{}", pascal(key));
        let source = format!("json['{key}']");
        let (ty, read) = decode(&mut nested, emitted, &core, &source, &class_name, 0)?;
        let collection = matches!(kind_of(&core), Some("array"))
            || (kind_of(&core) == Some("object") && ty.starts_with("Map<"));
        let open = ty == "Object?";
        let (declared, param, value) = if collection {
            let empty = if ty.starts_with("List<") { "[]" } else { "{}" };
            (
                ty.clone(),
                format!("    this.{dart} = const {empty},\n"),
                format!("{source} == null ? const {empty} : {read}"),
            )
        } else if open {
            (ty.clone(), format!("    this.{dart},\n"), source.clone())
        } else if required.contains(key.as_str()) && !nullable {
            (ty.clone(), format!("    required this.{dart},\n"), read)
        } else {
            (
                format!("{ty}?"),
                format!("    this.{dart},\n"),
                format!("{source} == null ? null : {read}"),
            )
        };
        if let Some(text) = field.get("description").and_then(Value::as_str) {
            docs(&mut fields, "  ", text);
        }
        let _ = writeln!(fields, "  final {declared} {dart};\n");
        params.push_str(&param);
        let _ = writeln!(reads, "    {dart}: {value},");
    }
    out.push('\n');
    if let Some(text) = node.get("description").and_then(Value::as_str) {
        docs(out, "", text);
    } else {
        let _ = writeln!(out, "/// The `{name}` shape.");
    }
    let _ = writeln!(out, "class {name} {{");
    if params.is_empty() {
        let _ = writeln!(out, "  const {name}();\n");
    } else {
        let _ = writeln!(out, "  const {name}({{\n{params}  }});\n");
    }
    out.push_str(&fields);
    let _ = writeln!(
        out,
        "  factory {name}.fromJson(Map<String, dynamic> json) => {name}(\n{reads}  );\n}}"
    );
    out.push_str(&nested);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dart_of(file: &str) -> String {
        generated()
            .unwrap()
            .into_iter()
            .find(|(path, _)| path.ends_with(file))
            .unwrap()
            .1
    }

    #[test]
    fn every_shape_has_a_schema_and_becomes_a_class() {
        let board = dart_of("board.g.dart");
        assert!(board.contains("class WireBoardRun {"), "{board}");
        assert!(board.contains("class WireBoardQueueEntry {"), "{board}");
        let mission = dart_of("mission.g.dart");
        assert!(mission.contains("class WireBoardMission {"), "{mission}");
        assert!(
            mission.contains("class WireBoardMissionHistory {"),
            "{mission}"
        );
        let station = dart_of("station.g.dart");
        assert!(station.contains("class WireStationBoard {"), "{station}");
        assert!(
            station.contains("class WireStationBoardStations {"),
            "{station}"
        );
    }

    #[test]
    fn nested_run_history_has_generated_variants() {
        let mission = dart_of("mission.g.dart");
        assert!(mission.contains("final WireBoardMissionHistoryStartsHistory history;"));
        assert!(mission.contains("final String providerId;"));
    }

    #[test]
    fn nested_theater_requirements_and_probes_have_generated_types() {
        let station = dart_of("station.g.dart");
        assert!(station.contains("final WireStationBoardStationsTheatersRequires? requires;"));
        assert!(station.contains("final List<String> tools;"));
        assert!(station.contains("final Map<String, String> found;"));
        assert!(station.contains("final String requirement;"));
    }

    #[test]
    fn a_field_is_read_as_the_schema_says() {
        let board = dart_of("board.g.dart");
        for line in [
            "final String operationId;",
            "final String? state;",
            "final double? updatedAt;",
            "final List<String> exposure;",
            "operationId: json['operation_id'] as String,",
            "sequence: (json['sequence'] as num).toInt(),",
            "updatedAt: json['updated_at'] == null ? null : (json['updated_at'] as num).toDouble(),",
        ] {
            assert!(board.contains(line), "{line}\n{board}");
        }
    }

    #[test]
    fn a_name_is_dart_camel_case_and_a_reserved_word_is_not_used() {
        assert_eq!(camel("updated_at"), "updatedAt");
        assert_eq!(camel("default"), "defaultValue");
        assert_eq!(pascal("head_of_station"), "HeadOfStation");
    }
}
