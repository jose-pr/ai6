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
