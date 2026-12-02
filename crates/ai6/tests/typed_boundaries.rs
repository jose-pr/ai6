// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A per-file cap on untyped JSON in the Station, gateway, CLI and providers.
//! Lower the baseline as boundaries become typed. For intentionally open data,
//! put `// typed-boundary: free-form <reason>` immediately above the hit.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

const PATTERNS: [&str; 6] = [
    "json!",
    "Value",
    "from_str",
    "from_value",
    "get/as_*",
    "String field",
];
type Counts = [usize; PATTERNS.len()];

#[derive(Clone, Copy)]
struct Token<'a> {
    text: &'a str,
    line: usize,
}

fn quoted_end(source: &str, start: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut quote = start;
    if matches!(bytes[quote], b'b' | b'c') {
        quote += 1;
    }
    if bytes.get(quote) == Some(&b'r') {
        quote += 1;
        let before_hashes = quote;
        while bytes.get(quote) == Some(&b'#') {
            quote += 1;
        }
        if bytes.get(quote) != Some(&b'"') {
            return None;
        }
        let close = &source[before_hashes..=quote];
        let close: String = close.chars().rev().collect();
        return source[quote + 1..]
            .find(&close)
            .map(|offset| quote + 1 + offset + close.len());
    }
    let delimiter = *bytes.get(quote)?;
    if delimiter == b'\'' {
        // A lifetime such as 'static has no closing quote after its first scalar.
        let tail = &source[quote + 1..];
        if !tail.starts_with('\\') {
            let width = tail.chars().next()?.len_utf8();
            return tail[width..].starts_with('\'').then_some(quote + width + 2);
        }
    } else if delimiter != b'"' {
        return None;
    }
    let mut end = quote + 1;
    while let Some(&byte) = bytes.get(end) {
        match byte {
            b'\\' => end += 2,
            byte if byte == delimiter => return Some(end + 1),
            _ => end += 1,
        }
    }
    None
}

fn tokens(source: &str) -> Vec<Token<'_>> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let (mut start, mut line) = (0, 1);
    while start < bytes.len() {
        let rest = &source[start..];
        let (end, keep) = if rest.starts_with("//") {
            (start + rest.find('\n').unwrap_or(rest.len()), false)
        } else if rest.starts_with("/*") {
            let (mut end, mut depth) = (start + 2, 1);
            while depth > 0 && end + 1 < bytes.len() {
                match &bytes[end..end + 2] {
                    b"/*" => {
                        depth += 1;
                        end += 2;
                    }
                    b"*/" => {
                        depth -= 1;
                        end += 2;
                    }
                    _ => end += 1,
                }
            }
            (if depth == 0 { end } else { bytes.len() }, false)
        } else if bytes[start].is_ascii_whitespace() {
            (start + 1, false)
        } else if let Some(end) = quoted_end(source, start) {
            (end, true)
        } else if bytes[start].is_ascii_alphanumeric() || bytes[start] == b'_' {
            let width = rest
                .bytes()
                .take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
                .count();
            (start + width, true)
        } else if ["::", "->", "==", "!=", "<=", ">="]
            .iter()
            .any(|&pair| rest.starts_with(pair))
        {
            (start + 2, true)
        } else {
            (start + rest.chars().next().unwrap().len_utf8(), true)
        };
        let text = &source[start..end];
        if keep {
            tokens.push(Token { text, line });
        }
        line += text.bytes().filter(|byte| *byte == b'\n').count();
        start = end;
    }
    tokens
}

fn matches_at(tokens: &[Token<'_>], start: usize, expected: &[&str]) -> bool {
    tokens
        .get(start..start + expected.len())
        .is_some_and(|slice| {
            slice
                .iter()
                .map(|token| token.text)
                .eq(expected.iter().copied())
        })
}

fn closing(tokens: &[Token<'_>], start: usize, end: &str) -> Option<usize> {
    let open = tokens.get(start)?.text;
    let mut depth = 0;
    for (index, token) in tokens.iter().enumerate().skip(start) {
        if token.text == open {
            depth += 1;
        } else if token.text == end {
            depth -= 1;
            if depth == 0 {
                return Some(index);
            }
        }
    }
    None
}

fn test_only(tokens: &[Token<'_>]) -> bool {
    matches_at(tokens, 0, &["test"]) && tokens.len() == 1
        || matches_at(tokens, 0, &["all", "("])
            && tokens[2..].split(|token| token.text == ",").any(|part| {
                matches_at(part, 0, &["test"]) && part.get(1).is_none_or(|token| token.text == ")")
            })
}

fn production_tokens(tokens: Vec<Token<'_>>) -> Vec<Token<'_>> {
    let mut production = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        let mut item = None;
        if matches_at(&tokens, index, &["#", "[", "test", "]"]) {
            item = Some(index + 4);
        } else if matches_at(&tokens, index, &["#", "[", "cfg", "("])
            && let Some(end) = closing(&tokens, index + 3, ")")
            && test_only(&tokens[index + 4..end])
        {
            item = Some(end + 2);
        }
        if let Some(item) = item {
            index = item;
            while let Some(token) = tokens.get(index) {
                match token.text {
                    ";" => break,
                    "{" => {
                        index = closing(&tokens, index, "}").unwrap();
                        break;
                    }
                    "[" => index = closing(&tokens, index, "]").unwrap(),
                    "(" => index = closing(&tokens, index, ")").unwrap(),
                    _ => {}
                }
                index += 1;
            }
        } else {
            production.push(tokens[index]);
        }
        index += 1;
    }
    production
}

struct Imports<'a> {
    json_modules: Vec<&'a str>,
    json_macros: Vec<&'a str>,
    values: Vec<&'a str>,
    readers: Vec<(&'a str, &'a str)>,
    bare_value_is_json: bool,
}

impl<'a> Imports<'a> {
    fn read(tokens: &[Token<'a>]) -> Self {
        let mut imports = Self {
            json_modules: vec!["serde_json"],
            json_macros: vec!["json"],
            values: vec![],
            readers: vec![],
            bare_value_is_json: true,
        };
        imports.bare_value_is_json = !tokens.windows(2).any(|pair| {
            matches!(pair[0].text, "struct" | "enum" | "type") && pair[1].text == "Value"
        });
        let mut has_json_value = false;
        for statement in tokens.split(|token| token.text == ";") {
            let Some(start) = statement.iter().rposition(|token| token.text == "use") else {
                continue;
            };
            let path = &statement[start + 1..];
            let is_json = path.iter().any(|token| token.text == "serde_json");
            for (index, token) in path.iter().enumerate() {
                let alias = path
                    .get(index + 2)
                    .filter(|_| matches_at(path, index + 1, &["as"]));
                let name = alias.map_or(token.text, |alias| alias.text);
                match token.text {
                    "serde_json" | "self" if is_json => {
                        if let Some(alias) = alias {
                            imports.json_modules.push(alias.text);
                        }
                    }
                    "Value" if is_json => {
                        imports.values.push(name);
                        has_json_value |= name == "Value";
                    }
                    "json" if is_json => imports.json_macros.push(name),
                    "Value"
                        if name == "Value"
                            && path.iter().any(|token| {
                                matches!(
                                    token.text,
                                    "db" | "rusqlite" | "toml" | "serde_yaml" | "guatiao"
                                )
                            }) =>
                    {
                        imports.bare_value_is_json = false
                    }
                    "from_str" | "from_value" if is_json => {
                        imports.readers.push((name, token.text))
                    }
                    _ => {}
                }
            }
        }
        imports.bare_value_is_json |= has_json_value;
        imports
    }

    fn json_value(&self, tokens: &[Token<'_>], index: usize) -> bool {
        let name = tokens[index].text;
        if index >= 2 && tokens[index - 1].text == "::" {
            return name == "Value" && self.json_qualifier(tokens, index);
        }
        name == "Value" && self.bare_value_is_json || self.values.contains(&name)
    }

    fn contains_value(&self, tokens: &[Token<'_>]) -> bool {
        tokens
            .iter()
            .enumerate()
            .any(|(index, _)| self.json_value(tokens, index))
    }

    fn json_reader(&self, tokens: &[Token<'a>], index: usize) -> Option<&'a str> {
        let name = tokens[index].text;
        if index >= 2 && tokens[index - 1].text == "::" {
            return (matches!(name, "from_str" | "from_value")
                && self.json_qualifier(tokens, index))
            .then_some(name);
        }
        self.readers
            .iter()
            .find_map(|&(alias, original)| (alias == name).then_some(original))
    }

    fn json_qualifier(&self, tokens: &[Token<'_>], index: usize) -> bool {
        self.json_modules.contains(&tokens[index - 2].text)
            || index >= 4
                && matches_at(tokens, index - 3, &["::", "value", "::"])
                && self.json_modules.contains(&tokens[index - 4].text)
    }
}

fn accessor(name: &str) -> bool {
    matches!(
        name,
        "as_str"
            | "as_bool"
            | "as_i64"
            | "as_u64"
            | "as_f64"
            | "as_number"
            | "as_object"
            | "as_object_mut"
            | "as_array"
            | "as_array_mut"
            | "as_null"
    )
}

fn get_then_as(tokens: &[Token<'_>], open: usize) -> bool {
    let Some(close) = closing(tokens, open, ")") else {
        return false;
    };
    let next = close + 1 + usize::from(matches_at(tokens, close + 1, &["?"]));
    if matches_at(tokens, next, &[".", "and_then", "("]) {
        return closing(tokens, next + 2, ")").is_some_and(|end| {
            tokens[next + 3..end]
                .windows(2)
                .any(|pair| matches!(pair[0].text, "." | "::") && accessor(pair[1].text))
        });
    }
    matches_at(tokens, next, &["."])
        && tokens
            .get(next + 1)
            .is_some_and(|token| accessor(token.text))
}

fn untyped_read(tokens: &[Token<'_>], index: usize, imports: &Imports<'_>) -> bool {
    // Explicit target, including containers of Value.
    let mut open = index + 1;
    if matches_at(tokens, open, &["::", "<"]) {
        let Some(end) = closing(tokens, open + 1, ">") else {
            return false;
        };
        if !matches_at(tokens, open + 2, &["_", ">"]) {
            return imports.contains_value(&tokens[open + 2..end]);
        }
        open = end + 1;
    }
    if !matches_at(tokens, open, &["("]) {
        return false;
    }
    let statement = tokens[..index]
        .rsplit(|token| matches!(token.text, ";" | "{" | "}"))
        .next()
        .unwrap();
    if let Some(equals) = statement.iter().rposition(|token| token.text == "=")
        && imports.contains_value(&statement[..equals])
    {
        return true;
    }
    // A JSON accessor on the result also makes an inferred read untyped.
    let mut next = closing(tokens, open, ")").unwrap() + 1;
    while next < tokens.len() {
        if matches_at(tokens, next, &["?"]) {
            next += 1;
        } else if matches_at(tokens, next, &["."])
            && tokens.get(next + 1).is_some_and(|token| {
                accessor(token.text) || token.text == "get" && get_then_as(tokens, next + 2)
            })
        {
            return true;
        } else if matches_at(tokens, next + 2, &["("]) && matches_at(tokens, next, &["."]) {
            let end = closing(tokens, next + 2, ")").unwrap();
            let fallback = &tokens[next + 3..end];
            if matches!(tokens[next + 1].text, "unwrap_or" | "unwrap_or_else")
                && (imports.contains_value(fallback)
                    || fallback.windows(2).any(|pair| {
                        imports.json_macros.contains(&pair[0].text) && pair[1].text == "!"
                    }))
            {
                return true;
            }
            next = end + 1;
        } else {
            break;
        }
    }
    // The return type can supply Value for a tail expression or an early return.
    let Some(function) = tokens[..index].iter().rposition(|token| token.text == "fn") else {
        return false;
    };
    let Some(body) = tokens[function..index]
        .iter()
        .position(|token| token.text == "{")
    else {
        return false;
    };
    let signature = &tokens[function..function + body];
    (matches_at(tokens, next, &["}"]) || matches_at(statement, 0, &["return"]))
        && signature
            .iter()
            .rposition(|token| token.text == "->")
            .is_some_and(|arrow| imports.contains_value(&signature[arrow + 1..]))
}

fn rust_hits(source: &str) -> Vec<(usize, usize)> {
    let tokens = production_tokens(tokens(source));
    let imports = Imports::read(&tokens);
    let mut hits = Vec::new();
    let mut in_use = false;
    for (index, token) in tokens.iter().enumerate() {
        match token.text {
            "use" => in_use = true,
            ";" => in_use = false,
            _ if in_use => {}
            name if imports.json_macros.contains(&name)
                && matches_at(&tokens, index + 1, &["!"]) =>
            {
                hits.push((token.line, 0))
            }
            _ if imports.json_value(&tokens, index) => hits.push((token.line, 1)),
            "get" | "get_mut" | "pointer" | "pointer_mut"
                if index > 0
                    && tokens[index - 1].text == "."
                    && matches_at(&tokens, index + 1, &["("])
                    && get_then_as(&tokens, index + 1) =>
            {
                hits.push((token.line, 4))
            }
            _ => {
                if let Some(reader) = imports.json_reader(&tokens, index)
                    && untyped_read(&tokens, index, &imports)
                {
                    hits.push((token.line, if reader == "from_str" { 2 } else { 3 }));
                }
            }
        }
    }
    hits
}

fn kinds_hits(source: &str) -> Vec<(usize, usize)> {
    // The manifest represents slot arguments and value fields as named objects.
    // Walk the objects at their own nesting level, independent of key order.
    serde_json::from_str::<serde_json::Value>(source).expect("valid kinds.json");
    let tokens = tokens(source);
    let mut hits = Vec::new();
    for (index, _) in tokens
        .iter()
        .enumerate()
        .filter(|(_, token)| token.text == "{")
    {
        let (mut key, mut name, mut string) = (index + 1, None, false);
        while matches_at(&tokens, key + 1, &[":"]) {
            let value = tokens[key + 2];
            match tokens[key].text {
                "\"name\""
                    if matches!(
                        value.text,
                        "\"json\""
                            | "\"params\""
                            | "\"arguments\""
                            | "\"settings\""
                            | "\"schema\""
                            | "\"form\""
                    ) =>
                {
                    name = Some(value.line)
                }
                "\"type\"" => {
                    string = matches!(value.text, "\"str\"" | "\"string\"" | "\"String\"")
                }
                _ => {}
            }
            key = match value.text {
                "[" => closing(&tokens, key + 2, "]").unwrap() + 1,
                "{" => closing(&tokens, key + 2, "}").unwrap() + 1,
                "-" => key + 4,
                _ => key + 3,
            };
            if !matches_at(&tokens, key, &[","]) {
                break;
            }
            key += 1;
        }
        if let Some(line) = name.filter(|_| string) {
            hits.push((line, 5));
        }
    }
    hits
}

fn excluded(name: &str) -> bool {
    let stem = name.strip_suffix(".rs").unwrap_or(name);
    matches!(stem, "test" | "tests" | "testing" | "standin" | "stand_in")
        || stem.ends_with("_tests")
        || ["fake_", "mock_", "stub_", "standin_", "stand_in_"]
            .iter()
            .any(|prefix| stem.starts_with(prefix))
}

fn rust_files(dir: &Path, visit: &mut impl FnMut(&Path)) {
    for entry in fs::read_dir(dir).unwrap_or_else(|error| panic!("{}: {error}", dir.display())) {
        let entry = entry.unwrap();
        if excluded(&entry.file_name().to_string_lossy()) {
            continue;
        }
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            rust_files(&entry.path(), visit);
        } else if kind.is_file() && entry.path().extension().is_some_and(|ext| ext == "rs") {
            visit(&entry.path());
        }
    }
}

fn provider_sources(dir: &Path, visit: &mut impl FnMut(&Path)) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        if !entry.file_type().unwrap().is_dir() || excluded(&entry.file_name().to_string_lossy()) {
            continue;
        }
        if entry.file_name() == "src" {
            rust_files(&entry.path(), visit);
        } else {
            provider_sources(&entry.path(), visit);
        }
    }
}

fn exempt(lines: &[&str], line: usize) -> bool {
    line.checked_sub(2)
        .and_then(|previous| lines.get(previous))
        .and_then(|previous| {
            previous
                .trim_start()
                .strip_prefix("// typed-boundary: free-form ")
        })
        .is_some_and(|reason| !reason.trim().is_empty())
}

fn inventory(root: &Path, mut visit: impl FnMut(String, Vec<(usize, usize)>)) {
    let mut scan = |path: &Path| {
        let relative = path
            .strip_prefix(root)
            .unwrap()
            .to_str()
            .unwrap()
            .replace('\\', "/");
        // These test-only modules have descriptive names rather than a *_tests suffix.
        if matches!(
            relative.as_str(),
            "crates/ai6/src/directorates/q/sealing/envelope/attacks.rs"
                | "crates/ai6/src/directorates/registry/suite.rs"
        ) {
            return;
        }
        let source = fs::read_to_string(path).unwrap_or_else(|error| panic!("{relative}: {error}"));
        let mut hits = if relative.ends_with("/kinds.json") {
            kinds_hits(&source)
        } else {
            rust_hits(&source)
        };
        let lines: Vec<_> = source.lines().collect();
        hits.retain(|&(line, _)| !exempt(&lines, line));
        if !hits.is_empty() {
            visit(relative, hits);
        }
    };
    for dir in [
        "crates/ai6/src",
        "crates/universal-exports/src",
        "crates/ai6ctl/src",
    ] {
        rust_files(&root.join(dir), &mut scan);
    }
    provider_sources(&root.join("crates/providers"), &mut scan);
    scan(&root.join("crates/ai6/kinds.json"));
}

#[test]
fn scanner_counts_code_and_honors_immediate_exemptions() {
    let source = r##"use serde_json::{self as json, Value as Document, from_str as read};
const _: &str = r#"json!(); serde_json::Value"#;
// serde_json::json!({});
#[cfg(test)]
mod tests { fn fake() { serde_json::json!({}); } }
struct Request {
    // typed-boundary: free-form caller-supplied extension
    extension: json::Value,
    // typed-boundary: free-form
    fixed: serde_json::value::Value,
}
fn read_request() {
    let data: Document = read("{}").unwrap();
    let _ = data.get("field")
        .and_then(|v| v.as_str());
    let _ = json::json!({});
    let _ = serde_json::from_value::<Document>(data);
    let _ = serde_json::from_str::<Request>("{}");
}
fn typed(rows: &[Document]) -> Option<Request> {
    rows.iter()
        .find(|row| row.get("kind").and_then(Document::as_str) == Some("request"))
        .and_then(|row| serde_json::from_value(row.clone()).ok())
}
"##;
    let lines: Vec<_> = source.lines().collect();
    let hits: Vec<_> = rust_hits(source)
        .into_iter()
        .filter(|(line, _)| !exempt(&lines, *line))
        .collect();
    assert_eq!(
        hits,
        [
            (10, 1),
            (13, 1),
            (13, 2),
            (14, 4),
            (16, 0),
            (17, 3),
            (17, 1),
            (20, 1),
            (22, 4),
            (22, 1)
        ]
    );
}

#[test]
fn scanner_checks_named_string_fields_in_kinds() {
    let source = r#"{"kinds":[{"name":"probe","slots":[
        {"name":"probe","args":[{"type":"str","name":"params"}]},
        {"name":"schema","answer":{"type":"value"}},
        {"name":"settings","type":"value","fields":[{"name":"form","type":"string"}]}
    ]}]}"#;
    assert_eq!(kinds_hits(source), [(2, 5), (4, 5)]);
}

#[test]
fn typed_boundaries_do_not_regress() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut baseline = BTreeMap::<&str, Counts>::new();
    for line in include_str!("typed_boundaries.tsv").lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let mut fields = line.split('\t');
        let file = fields.next().unwrap();
        let counts = std::array::from_fn(|_| fields.next().unwrap().parse().unwrap());
        assert!(
            fields.next().is_none() && baseline.insert(file, counts).is_none(),
            "{line}"
        );
    }
    let mut failures = Vec::new();
    inventory(&root, |file, hits| {
        let mut actual = [0; PATTERNS.len()];
        for (_, pattern) in hits {
            actual[pattern] += 1;
        }
        let limit = baseline.get(file.as_str()).copied().unwrap_or_default();
        for (index, pattern) in PATTERNS.iter().enumerate() {
            if actual[index] > limit[index] {
                failures.push(format!(
                    "{file}: {pattern} increased from {} to {}",
                    limit[index], actual[index]
                ));
            }
        }
    });
    failures.sort();
    assert!(
        failures.is_empty(),
        "Untyped JSON boundary counts rose:\n{}",
        failures.join("\n")
    );
}
