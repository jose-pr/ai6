//! A live report: a view whose bindings read the feeds its page declares.
//!
//! The gateway writes each feed's answer, read as the viewer, into the surface's data model at
//! `/feeds/NAME`; the surface itself writes nothing there. This module holds what a surface must
//! satisfy to be one: every `@path` or template path that names a feed names a declared one,
//! every declared feed is read by something, nothing writes under `/feeds`, and no form is
//! drawn.

use std::collections::BTreeSet;

use super::defined_by;
use super::model::{DataValue, Kind, MessageBody, View};

/// The first segment of every feed's place in the data model.
pub(crate) const FEEDS: &str = "feeds";

/// What a read of a pointer reaches among the feeds.
enum Reach {
    /// Not a feed: the surface's own data, or an item of a template.
    Nothing,
    /// The whole model or `/feeds`: every feed.
    All,
    /// One feed.
    One(String),
}

fn reach(pointer: &str) -> Reach {
    if pointer.is_empty() {
        return Reach::All;
    }
    if !pointer.starts_with('/') {
        return Reach::Nothing;
    }
    let mut segments = pointer
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(|segment| segment.replace("~1", "/").replace("~0", "~"));
    match (segments.next().as_deref(), segments.next()) {
        (None, _) | (Some(FEEDS), None) => Reach::All,
        (Some(FEEDS), Some(name)) => Reach::One(name),
        _ => Reach::Nothing,
    }
}

/// Checks `view` as the surface of a live report reading `feeds`.
///
/// # Errors
///
/// What is wrong, in words for her.
pub(crate) fn check(view: &View, feeds: &[&str]) -> Result<(), String> {
    if feeds.is_empty() {
        return Err("a live report reads at least one feed".to_owned());
    }
    let mut read = Reads {
        feeds,
        used: BTreeSet::new(),
    };
    for message in &view.messages {
        match &message.body {
            MessageBody::CreateSurface(create) => {
                if create
                    .data_model
                    .as_ref()
                    .is_some_and(|data| data.contains(FEEDS))
                {
                    return Err(format!(
                        "createSurface.dataModel names {FEEDS:?}: the feeds' data is the gateway's \
                         to write"
                    ));
                }
            }
            MessageBody::UpdateDataModel(update) => {
                let path = update.path.as_deref().unwrap_or("/");
                let writes_feeds = match reach(path) {
                    Reach::Nothing => false,
                    Reach::One(_) => true,
                    Reach::All => {
                        path.trim_matches('/') == FEEDS
                            || update
                                .value
                                .object()
                                .is_some_and(|object| object.contains(FEEDS))
                    }
                };
                if writes_feeds {
                    return Err(format!(
                        "updateDataModel writes {path:?}: the feeds' data is the gateway's to \
                         write"
                    ));
                }
            }
            MessageBody::UpdateComponents(_) => {}
        }
        for component in defined_by(message) {
            if matches!(component.kind, Kind::Ai6Form(_)) {
                return Err(format!(
                    "component {:?} is a form: a live report holds none, since nothing would \
                     receive it",
                    component.id
                ));
            }
            let data = DataValue::of(component)
                .map_err(|why| format!("component {:?}: {why}", component.id))?;
            read.walk(&data)?;
        }
    }
    if let Some(unread) = feeds.iter().find(|name| !read.used.contains(**name)) {
        return Err(format!(
            "feed {unread} is declared and nothing reads it: bind a component to \
             {{\"@path\": \"/{FEEDS}/{unread}\"}} or drop the feed"
        ));
    }
    Ok(())
}

/// The feeds the components of a surface read.
struct Reads<'a> {
    feeds: &'a [&'a str],
    used: BTreeSet<&'a str>,
}

impl<'a> Reads<'a> {
    fn walk(&mut self, value: &DataValue) -> Result<(), String> {
        match value {
            DataValue::List(items) => items.iter().try_for_each(|item| self.walk(item)),
            DataValue::Object(object) => {
                if let Some(pointer) = object.member("@path").and_then(DataValue::text) {
                    self.read(pointer)?;
                }
                // A template's `path` names the list its item component repeats over.
                if object.contains("componentId")
                    && let Some(pointer) = object.member("path").and_then(DataValue::text)
                {
                    self.read(pointer)?;
                }
                object.values().try_for_each(|member| self.walk(member))
            }
            DataValue::Text(text) => self.expressions(text),
            DataValue::Null | DataValue::Bool(_) | DataValue::Number(_) => Ok(()),
        }
    }

    /// The paths a `formatString` text names in its `${...}` expressions.
    fn expressions(&mut self, text: &str) -> Result<(), String> {
        let mut rest = text;
        while let Some(start) = rest.find("${") {
            let inner = &rest[start + 2..];
            let end = inner.find('}').unwrap_or(inner.len());
            let mut expression = &inner[..end];
            while let Some(at) = expression.find(&format!("/{FEEDS}")) {
                expression = &expression[at..];
                let path_end = expression
                    .find(|c: char| {
                        !(c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '~'))
                    })
                    .unwrap_or(expression.len());
                self.read(&expression[..path_end])?;
                expression = &expression[path_end..];
            }
            rest = &inner[end..];
        }
        Ok(())
    }

    fn read(&mut self, pointer: &str) -> Result<(), String> {
        match reach(pointer) {
            Reach::Nothing => {}
            Reach::All => self.used.extend(self.feeds.iter().copied()),
            Reach::One(name) => match self.feeds.iter().find(|feed| **feed == name) {
                Some(feed) => {
                    self.used.insert(feed);
                }
                None => {
                    return Err(format!(
                        "{pointer:?} reads feed {name:?}, which the page does not declare \
                         (declared: {})",
                        self.feeds.join(", ")
                    ));
                }
            },
        }
        Ok(())
    }
}
