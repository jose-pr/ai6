//! A2UI surfaces an agent attaches to the text of a Report.
//!
//! The text stays the record. A surface rides in it as a fenced block whose info string is
//! `a2ui` and whose body is what `show` takes (`{"messages": [...]}`); Outer Office draws the
//! block as the surface, beside the rest of the text, and keeps the text whole. Nothing is added
//! to the record, so one without a surface reads and serializes as it always did.
//!
//! A person's filing is checked here before it is kept, by the same validator as `show`
//! (`dev.coqui.ai6/views/1.0` and the view limits). Outer Office checks again when it draws, so
//! a Report an Agent filed, or a final report, is drawn only when it passes there too.

use coqui_acp_api::jsonrpc::Carried;
use coqui_acp_api::mcp::ToolCall;

use super::AssistantConfig;
use super::{tools, views};

/// The info string that marks a fenced block as a surface.
const INFO: &str = "a2ui";

/// A fenced block being read.
struct Fence<'a> {
    mark: char,
    length: usize,
    surface: bool,
    body: Vec<&'a str>,
}

/// The run of one fence character at the start of `line` (after up to three spaces), and the rest
/// of the line.
fn fence_start(line: &str) -> Option<(char, usize, &str)> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let mark = rest
        .chars()
        .next()
        .filter(|mark| matches!(mark, '`' | '~'))?;
    let length = rest.chars().take_while(|&c| c == mark).count();
    (length >= 3).then(|| (mark, length, &rest[length..]))
}

/// The bodies of the surface fences in `text`, in order. A fence nested in another, one never
/// closed and one indented as a code block are text.
pub(crate) fn fenced(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut open: Option<Fence<'_>> = None;
    for line in text.lines() {
        let Some(fence) = open.as_mut() else {
            if let Some((mark, length, info)) = fence_start(line)
                && (mark == '~' || !info.contains('`'))
            {
                open = Some(Fence {
                    mark,
                    length,
                    surface: mark == '`' && info.trim() == INFO,
                    body: Vec::new(),
                });
            }
            continue;
        };
        let closes = fence_start(line).is_some_and(|(mark, length, rest)| {
            mark == fence.mark && length >= fence.length && rest.trim().is_empty()
        });
        if !closes {
            fence.body.push(line);
            continue;
        }
        if fence.surface {
            found.push(fence.body.join("\n"));
        }
        open = None;
    }
    found
}

/// Whether every surface in `text` is a view `show` would accept under `config`.
///
/// # Errors
///
/// What is wrong with the first that is not, naming it by its place in the text.
pub(crate) fn check(text: &str, config: &AssistantConfig) -> Result<(), String> {
    for (index, body) in fenced(text).iter().enumerate() {
        let place = index + 1;
        let carried: Carried = serde_json::from_str(body)
            .map_err(|error| format!("surface {place} is not JSON: {error}"))?;
        let call = ToolCall::raw("show", carried);
        views::from_call(&call, &config.views, config.route_limits()).map_err(|reason| {
            // The reason echoes what was sent, so it is cut as `show`'s is.
            let reason = tools::cut_chars(&reason, config.gateway.result_chars);
            format!("surface {place}: {reason}")
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;
    use serde_json::{Value, json};

    use super::*;

    #[derive(Deserialize)]
    struct Case {
        name: String,
        text: String,
        surfaces: Vec<String>,
    }

    /// The cases Outer Office reads its fences by too.
    fn cases() -> Vec<Case> {
        serde_json::from_str(include_str!(
            "../../../../clients/outer-office/test/fixtures/surface_fences.json"
        ))
        .unwrap()
    }

    fn fixture() -> Value {
        serde_json::from_str(include_str!(
            "../../../../clients/outer-office/test/fixtures/assistant_views.json"
        ))
        .unwrap()
    }

    fn fenced_view(view: &Value) -> String {
        format!("A finding.\n```a2ui\n{view}\n```\nAnd what follows.\n")
    }

    #[test]
    fn the_fences_are_read_as_the_app_reads_them() {
        for case in cases() {
            assert_eq!(fenced(&case.text), case.surfaces, "{}", case.name);
        }
    }

    #[test]
    fn a_valid_surface_passes_and_text_with_none_passes() {
        let fixture = fixture();
        let config = AssistantConfig::default();
        for (name, view) in fixture["valid"].as_object().unwrap() {
            assert_eq!(check(&fenced_view(view), &config), Ok(()), "{name}");
        }
        assert_eq!(check("No surface here.\n", &config), Ok(()));
    }

    #[test]
    fn a_surface_the_catalog_refuses_is_refused_with_its_place() {
        let fixture = fixture();
        let config = AssistantConfig::default();
        let mut refused = 0;
        for case in fixture["invalid"].as_array().unwrap() {
            let (Some(reason), view) = (case["reason"].as_str(), &case["view"]) else {
                continue;
            };
            if case["limits"].is_object() {
                continue;
            }
            let error = check(&fenced_view(view), &config).expect_err(reason);
            assert!(error.starts_with("surface "), "{error}");
            refused += 1;
        }
        assert!(refused > 20, "the shared invalid cases were read");
    }

    #[test]
    fn a_surface_that_is_not_json_or_calls_a_function_is_refused() {
        let config = AssistantConfig::default();
        let error = check("```a2ui\nnot json\n```\n", &config).unwrap_err();
        assert!(error.starts_with("surface 1 is not JSON"), "{error}");
        let call = json!({"messages": [{"version": "1.0", "callRendererFunction": {
            "surfaceId": "s", "name": "x"
        }}]});
        let error = check(&fenced_view(&call), &config).unwrap_err();
        assert!(error.starts_with("surface 1: "), "{error}");
    }
}
