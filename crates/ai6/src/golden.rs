//! Fixed-text fixtures for tests: output recorded from code that is known good, compared
//! byte for byte. Set `AI6_BLESS=1` to write a fixture instead of comparing.

use std::path::PathBuf;

/// Compares `actual` with `tests/fixtures/typed_misc/<name>`, or writes it when `AI6_BLESS` is set.
pub(crate) fn check(name: &str, actual: &str) {
    let path: PathBuf = [
        env!("CARGO_MANIFEST_DIR"),
        "tests",
        "fixtures",
        "typed_misc",
        name,
    ]
    .iter()
    .collect();
    if std::env::var_os("AI6_BLESS").is_some() {
        std::fs::write(&path, actual).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{name}: {error}"));
    assert_eq!(want, actual, "{name}");
}

/// `text` with the value of each pretty-printed member named in `keys` replaced by `"<masked>"`:
/// the members a clock or a generator sets, which a fixture cannot hold.
pub(crate) fn mask(text: &str, keys: &[&str]) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let trimmed = line.trim_start();
        let hit = keys
            .iter()
            .find(|key| trimmed.starts_with(&format!("\"{key}\": ")));
        match hit {
            Some(key) => {
                let indent = &line[..line.len() - trimmed.len()];
                let comma = if line.ends_with(',') { "," } else { "" };
                out.push_str(&format!("{indent}\"{key}\": \"<masked>\"{comma}\n"));
            }
            None => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    out
}

/// `text` with the digits of each duration a clock sets (`for 12s`, `lapsed 3s ago`,
/// `for 1000 seconds`) replaced by `<n>`.
pub(crate) fn calm(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < chars.len() {
        if !chars[at].is_ascii_digit() {
            out.push(chars[at]);
            at += 1;
            continue;
        }
        let mut end = at;
        while end < chars.len() && chars[end].is_ascii_digit() {
            end += 1;
        }
        let before: String = chars[..at].iter().collect();
        let after: String = chars[end..].iter().take(8).collect();
        let unit = after.starts_with(" seconds")
            || after.starts_with('s')
                && after
                    .chars()
                    .nth(1)
                    .is_none_or(|next| !next.is_ascii_alphanumeric());
        if unit && (before.ends_with("for ") || before.ends_with("lapsed ")) {
            out.push_str("<n>");
        } else {
            out.extend(&chars[at..end]);
        }
        at = end;
    }
    out
}
