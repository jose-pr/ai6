//! Atlassian Document Format: Jira Cloud's rich text, reduced to plain text and back.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};

/// A Jira Atlassian Document Format (ADF) document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Document {
    #[serde(rename = "type")]
    kind: DocType,
    #[serde(default = "default_version")]
    version: u8,
    #[serde(default, deserialize_with = "null_as_default")]
    content: Vec<Node>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum DocType {
    #[serde(rename = "doc")]
    Doc,
}

fn default_version() -> u8 {
    1
}

fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
enum Node {
    Known(KnownNode),
    Extension(ExtensionNode),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
enum KnownNode {
    #[serde(rename = "text")]
    Text {
        text: String,
        #[serde(
            default,
            deserialize_with = "null_as_default",
            skip_serializing_if = "Vec::is_empty"
        )]
        marks: Vec<Mark>,
    },
    #[serde(rename = "hardBreak")]
    HardBreak,
    #[serde(rename = "mention")]
    Mention {
        #[serde(default)]
        attrs: Option<TextAttr>,
    },
    #[serde(rename = "inlineCard")]
    InlineCard {
        #[serde(default)]
        attrs: Option<UrlAttr>,
    },
    #[serde(rename = "blockCard")]
    BlockCard {
        #[serde(default)]
        attrs: Option<UrlAttr>,
    },
    #[serde(rename = "embedCard")]
    EmbedCard {
        #[serde(default)]
        attrs: Option<UrlAttr>,
    },
    #[serde(rename = "emoji")]
    Emoji {
        #[serde(default)]
        attrs: Option<EmojiAttrs>,
    },
    #[serde(rename = "status")]
    Status {
        #[serde(default)]
        attrs: Option<TextAttr>,
    },
    #[serde(rename = "date")]
    Date {
        #[serde(default)]
        attrs: Option<DateAttrs>,
    },
    #[serde(rename = "paragraph")]
    Paragraph {
        #[serde(
            default,
            deserialize_with = "null_as_default",
            skip_serializing_if = "Vec::is_empty"
        )]
        content: Vec<Node>,
    },
    #[serde(rename = "heading")]
    Heading {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attrs: Option<HeadingAttrs>,
        #[serde(
            default,
            deserialize_with = "null_as_default",
            skip_serializing_if = "Vec::is_empty"
        )]
        content: Vec<Node>,
    },
    #[serde(rename = "codeBlock")]
    CodeBlock {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attrs: Option<CodeBlockAttrs>,
        #[serde(
            default,
            deserialize_with = "null_as_default",
            skip_serializing_if = "Vec::is_empty"
        )]
        content: Vec<Node>,
    },
    #[serde(rename = "bulletList")]
    BulletList {
        #[serde(
            default,
            deserialize_with = "null_as_default",
            skip_serializing_if = "Vec::is_empty"
        )]
        content: Vec<Node>,
    },
    #[serde(rename = "orderedList")]
    OrderedList {
        #[serde(
            default,
            deserialize_with = "null_as_default",
            skip_serializing_if = "Vec::is_empty"
        )]
        content: Vec<Node>,
    },
    #[serde(rename = "listItem")]
    ListItem {
        #[serde(
            default,
            deserialize_with = "null_as_default",
            skip_serializing_if = "Vec::is_empty"
        )]
        content: Vec<Node>,
    },
    #[serde(rename = "blockquote")]
    Blockquote {
        #[serde(
            default,
            deserialize_with = "null_as_default",
            skip_serializing_if = "Vec::is_empty"
        )]
        content: Vec<Node>,
    },
    #[serde(rename = "rule")]
    Rule,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ExtensionNode {
    #[serde(rename = "type")]
    kind: ExtensionKind,
    #[serde(
        default,
        deserialize_with = "null_as_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    content: Vec<Node>,
    #[serde(flatten)]
    // typed-boundary: free-form unfamiliar ADF extension nodes carry open attributes
    extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct ExtensionKind(String);

impl<'de> Deserialize<'de> for ExtensionKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let kind = String::deserialize(deserializer)?;
        if matches!(
            kind.as_str(),
            "text"
                | "hardBreak"
                | "mention"
                | "inlineCard"
                | "blockCard"
                | "embedCard"
                | "emoji"
                | "status"
                | "date"
                | "paragraph"
                | "heading"
                | "codeBlock"
                | "bulletList"
                | "orderedList"
                | "listItem"
                | "blockquote"
                | "rule"
        ) {
            return Err(serde::de::Error::custom(format!("malformed {kind} node")));
        }
        Ok(Self(kind))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct TextAttr {
    text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct UrlAttr {
    url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct EmojiAttrs {
    text: Option<String>,
    #[serde(rename = "shortName")]
    short_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct DateAttrs {
    timestamp: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct HeadingAttrs {
    level: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct CodeBlockAttrs {
    language: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
enum Mark {
    #[serde(rename = "link")]
    Link { attrs: LinkAttrs },
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct LinkAttrs {
    href: String,
}

/// Flattens an ADF document to plain text: one line per block, line breaks kept, links and
/// mentions as their visible text.
pub(crate) fn text(document: &Document) -> String {
    let mut out = String::new();
    for node in &document.content {
        walk(node, &mut out);
    }
    out.trim_end().to_owned()
}

fn walk(node: &Node, out: &mut String) {
    match node {
        Node::Known(known) => match known {
            KnownNode::Text { text, .. } => out.push_str(text),
            KnownNode::HardBreak => out.push('\n'),
            KnownNode::Mention { attrs } => out.push_str(
                attrs
                    .as_ref()
                    .and_then(|attrs| attrs.text.as_deref())
                    .unwrap_or("@someone"),
            ),
            KnownNode::InlineCard { attrs }
            | KnownNode::BlockCard { attrs }
            | KnownNode::EmbedCard { attrs } => out.push_str(
                attrs
                    .as_ref()
                    .and_then(|attrs| attrs.url.as_deref())
                    .unwrap_or_default(),
            ),
            KnownNode::Emoji { attrs } => out.push_str(
                attrs
                    .as_ref()
                    .and_then(|attrs| attrs.text.as_deref().or(attrs.short_name.as_deref()))
                    .unwrap_or_default(),
            ),
            KnownNode::Status { attrs } => out.push_str(
                attrs
                    .as_ref()
                    .and_then(|attrs| attrs.text.as_deref())
                    .unwrap_or_default(),
            ),
            KnownNode::Date { attrs } => {
                if let Some(day) = attrs
                    .as_ref()
                    .and_then(|attrs| attrs.timestamp.as_deref())
                    .and_then(utc_day)
                {
                    out.push_str(&day);
                }
            }
            KnownNode::Paragraph { content } => {
                walk_children(content, out);
                out.push('\n');
            }
            KnownNode::Heading { content, .. }
            | KnownNode::CodeBlock { content, .. }
            | KnownNode::Blockquote { content } => {
                walk_children(content, out);
                end_block(out);
            }
            KnownNode::ListItem { content } => {
                out.push_str("- ");
                walk_children(content, out);
                end_block(out);
            }
            KnownNode::Rule => end_block(out),
            KnownNode::BulletList { content } | KnownNode::OrderedList { content } => {
                walk_children(content, out);
            }
        },
        Node::Extension(extension) => {
            walk_children(&extension.content, out);
        }
    }
}

fn walk_children(children: &[Node], out: &mut String) {
    for child in children {
        walk(child, out);
    }
}

fn end_block(out: &mut String) {
    if !out.ends_with('\n') {
        out.push('\n');
    }
}

/// The UTC calendar day of a Unix time in milliseconds, which is how ADF stores a date.
fn utc_day(millis: &str) -> Option<String> {
    let seconds = millis.parse::<i64>().ok()?.div_euclid(1_000);
    let day = time::OffsetDateTime::from_unix_timestamp(seconds).ok()?;
    Some(format!(
        "{:04}-{:02}-{:02}",
        day.year(),
        u8::from(day.month()),
        day.day()
    ))
}

/// Turns Markdown into an ADF document: headings, bullet and numbered lists, fenced code
/// blocks, `[text](url)` links on `http` and `https` addresses, and one paragraph per other
/// line (a blank line is an empty paragraph). Everything else, raw HTML included, stays
/// literal text.
pub(crate) fn document(body: &str) -> Document {
    let mut blocks = Vec::new();
    let mut lines = body.lines().peekable();
    while let Some(line) = lines.next() {
        if let Some(rest) = line.trim_start().strip_prefix("```") {
            let language = rest.trim();
            let mut code = Vec::new();
            for next in lines.by_ref() {
                if next.trim_start().starts_with("```") {
                    break;
                }
                code.push(next);
            }
            let code = code.join("\n");
            // Jira refuses an empty text node.
            let content = if code.is_empty() {
                Vec::new()
            } else {
                vec![text_node(code)]
            };
            blocks.push(Node::Known(KnownNode::CodeBlock {
                attrs: (!language.is_empty()).then(|| CodeBlockAttrs {
                    language: language.to_owned(),
                }),
                content,
            }));
        } else if let Some((level, text)) = heading(line) {
            blocks.push(Node::Known(KnownNode::Heading {
                attrs: Some(HeadingAttrs { level }),
                content: inline(text),
            }));
        } else if let Some((ordered, text)) = list_item(line) {
            let mut items = vec![item(text)];
            while let Some(next) = lines.peek().and_then(|next| list_item(next)) {
                if next.0 != ordered {
                    break;
                }
                items.push(item(next.1));
                lines.next();
            }
            let list = if ordered {
                KnownNode::OrderedList { content: items }
            } else {
                KnownNode::BulletList { content: items }
            };
            blocks.push(Node::Known(list));
        } else if line.is_empty() {
            blocks.push(Node::Known(KnownNode::Paragraph {
                content: Vec::new(),
            }));
        } else {
            blocks.push(Node::Known(KnownNode::Paragraph {
                content: inline(line),
            }));
        }
    }
    Document {
        kind: DocType::Doc,
        version: 1,
        content: blocks,
    }
}

fn text_node(text: String) -> Node {
    Node::Known(KnownNode::Text {
        text,
        marks: Vec::new(),
    })
}

/// A `#` to `######` heading line: its level and text.
fn heading(line: &str) -> Option<(usize, &str)> {
    let hashes = line.bytes().take_while(|b| *b == b'#').count();
    let text = line[hashes..].strip_prefix(' ')?;
    ((1..=6).contains(&hashes) && !text.trim().is_empty()).then(|| (hashes, text.trim()))
}

/// A `- `, `* ` or `1. ` list line: whether it is numbered, and its text.
fn list_item(line: &str) -> Option<(bool, &str)> {
    let line = line.trim_start();
    if let Some(text) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
        return Some((false, text));
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let text = line[digits..].strip_prefix(". ")?;
    (digits > 0).then_some((true, text))
}

fn item(text: &str) -> Node {
    Node::Known(KnownNode::ListItem {
        content: vec![Node::Known(KnownNode::Paragraph {
            content: inline(text),
        })],
    })
}

/// Text with `[label](url)` links as link marks; any other character is literal.
fn inline(text: &str) -> Vec<Node> {
    let mut nodes = Vec::new();
    let mut plain = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('[') {
        let parsed = rest[start + 1..]
            .split_once("](")
            .and_then(|(label, tail)| {
                let (address, after) = tail.split_once(')')?;
                let web = address.starts_with("https://") || address.starts_with("http://");
                (web && !label.is_empty() && !label.contains('[') && !address.contains(' '))
                    .then_some((label, address, after))
            });
        match parsed {
            Some((label, address, after)) => {
                plain.push_str(&rest[..start]);
                if !plain.is_empty() {
                    nodes.push(text_node(std::mem::take(&mut plain)));
                }
                nodes.push(Node::Known(KnownNode::Text {
                    text: label.to_owned(),
                    marks: vec![Mark::Link {
                        attrs: LinkAttrs {
                            href: address.to_owned(),
                        },
                    }],
                }));
                rest = after;
            }
            None => {
                plain.push_str(&rest[..=start]);
                rest = &rest[start + 1..];
            }
        }
    }
    plain.push_str(rest);
    if !plain.is_empty() {
        nodes.push(text_node(plain));
    }
    nodes
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn nested_blocks_flatten_to_lines() {
        let doc: Document = serde_json::from_value(json!({
            "type": "doc", "version": 1,
            "content": [
                { "type": "paragraph", "content": [
                    { "type": "text", "text": "It fails " },
                    { "type": "mention", "attrs": { "text": "@sam" } },
                    { "type": "hardBreak" },
                    { "type": "text", "text": "often." }
                ]},
                { "type": "bulletList", "content": [
                    { "type": "listItem", "content": [
                        { "type": "paragraph", "content": [{ "type": "text", "text": "one" }] }
                    ]}
                ]}
            ]
        }))
        .unwrap();
        assert_eq!(text(&doc), "It fails @sam\noften.\n- one");
    }

    #[test]
    fn inline_atoms_keep_their_text() {
        let doc: Document = serde_json::from_value(json!({
            "type": "doc", "version": 1,
            "content": [{ "type": "paragraph", "content": [
                { "type": "emoji", "attrs": { "shortName": ":smile:", "text": "😄" } },
                { "type": "text", "text": " " },
                { "type": "emoji", "attrs": { "shortName": ":custom:" } },
                { "type": "text", "text": " " },
                { "type": "status", "attrs": { "text": "IN PROGRESS", "color": "blue" } },
                { "type": "text", "text": " " },
                { "type": "date", "attrs": { "timestamp": "1793491200000" } }
            ]}]
        }))
        .unwrap();
        assert_eq!(text(&doc), "😄 :custom: IN PROGRESS 2026-11-01");
    }

    #[test]
    fn dates_are_utc_days() {
        assert_eq!(utc_day("0").as_deref(), Some("1970-01-01"));
        assert_eq!(utc_day("1793491200000").as_deref(), Some("2026-11-01"));
        assert_eq!(utc_day("1709164800000").as_deref(), Some("2024-02-29"));
        assert_eq!(utc_day("-86400000").as_deref(), Some("1969-12-31"));
        assert_eq!(utc_day("soon"), None);
    }

    #[test]
    fn a_comment_document_keeps_one_paragraph_per_line() {
        let doc = document("a\n\nb");
        assert_eq!(doc.content.len(), 3);
        assert_eq!(text(&doc), "a\n\nb");
    }

    #[test]
    fn markdown_blocks_become_adf_blocks() {
        let doc = serde_json::to_value(document(
            "## Plan\n- one\n- two\n1. first\nSee [the PR](https://example.invalid/pr/1).\n\
             ```rust\nfn main() {}\n```",
        ))
        .unwrap();
        let kinds: Vec<&str> = doc["content"]
            .as_array()
            .unwrap()
            .iter()
            .map(|block| block["type"].as_str().unwrap())
            .collect();
        assert_eq!(
            kinds,
            [
                "heading",
                "bulletList",
                "orderedList",
                "paragraph",
                "codeBlock"
            ]
        );
        assert_eq!(doc["content"][0]["attrs"]["level"], 2);
        assert_eq!(doc["content"][1]["content"].as_array().unwrap().len(), 2);
        let link = &doc["content"][3]["content"][1];
        assert_eq!(link["text"], "the PR");
        assert_eq!(
            link["marks"][0]["attrs"]["href"],
            "https://example.invalid/pr/1"
        );
        assert_eq!(doc["content"][4]["attrs"]["language"], "rust");
        assert_eq!(doc["content"][4]["content"][0]["text"], "fn main() {}");
    }

    #[test]
    fn html_and_unsafe_links_stay_literal_text() {
        let doc = serde_json::to_value(document(
            "<script>x</script> [a](javascript:alert(1)) [b](https://ok.invalid)",
        ))
        .unwrap();
        let content = doc["content"][0]["content"].as_array().unwrap();
        assert_eq!(
            content[0]["text"],
            "<script>x</script> [a](javascript:alert(1)) "
        );
        assert_eq!(
            content[1]["marks"][0]["attrs"]["href"],
            "https://ok.invalid"
        );
        assert_eq!(doc.to_string().matches("\"link\"").count(), 1);
    }

    #[test]
    fn unfamiliar_extensions_preserve_content_and_malformed_known_nodes_fail() {
        let doc: Document = serde_json::from_value(json!({
            "type": "doc",
            "version": 1,
            "content": [{
                "type": "bodiedExtension",
                "attrs": { "extensionKey": "custom" },
                "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "inside" }] }]
            }]
        }))
        .unwrap();
        assert_eq!(text(&doc), "inside");

        let malformed = json!({
            "type": "doc",
            "version": 1,
            "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": 123 }] }]
        });
        assert!(serde_json::from_value::<Document>(malformed).is_err());
    }
}
