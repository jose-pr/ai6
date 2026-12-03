//! What this handler reads of Claude Code's stream-json lines: the members it uses, each read
//! leniently (a member of another type than the one used is as good as
//! absent), and nothing else of the line.

use std::marker::PhantomData;

use serde::Deserialize;
use serde::de::{Deserializer, IgnoredAny, MapAccess, Visitor, value::MapAccessDeserializer};

/// A member read when it has the type `T`; of another type it is as good as absent, whereas
/// [`Lenient::is_present`] still says the line had it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Lenient<T> {
    present: bool,
    read: Option<T>,
}

impl<T> Default for Lenient<T> {
    fn default() -> Self {
        Self {
            present: false,
            read: None,
        }
    }
}

impl<T> Lenient<T> {
    /// The member, when the line had it as a `T`.
    pub(crate) fn get(&self) -> Option<&T> {
        self.read.as_ref()
    }

    /// Whether the line had the member, of whatever type.
    pub(crate) fn is_present(&self) -> bool {
        self.present
    }
}

impl<T: Copy> Lenient<T> {
    pub(crate) fn copied(&self) -> Option<T> {
        self.read
    }
}

impl Lenient<String> {
    pub(crate) fn text(&self) -> Option<&str> {
        self.read.as_deref()
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Lenient<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Read<T> {
            Right(T),
            Other(IgnoredAny),
        }
        Ok(match Read::<T>::deserialize(deserializer)? {
            Read::Right(read) => Self {
                present: true,
                read: Some(read),
            },
            Read::Other(_) => Self {
                present: true,
                read: None,
            },
        })
    }
}

/// A JSON object read as `T`; any other JSON is refused, which a struct would not do (it reads a
/// JSON array as its members in order).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct JsonObject<T>(pub(crate) T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for JsonObject<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Members<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for Members<T> {
            type Value = JsonObject<T>;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a JSON object")
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<JsonObject<T>, A::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(JsonObject)
            }
        }
        deserializer.deserialize_map(Members(PhantomData))
    }
}

/// The object a member holds, when it holds one.
fn member<T>(held: &Lenient<JsonObject<T>>) -> Option<&T> {
    held.get().map(|object| &object.0)
}

/// One line of Claude Code's stream-json output.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct StreamLine {
    #[serde(rename = "type")]
    pub(crate) kind: Lenient<String>,
    pub(crate) subtype: Lenient<String>,
    pub(crate) session_id: Lenient<String>,
    pub(crate) result: Lenient<String>,
    pub(crate) is_error: Lenient<bool>,
    errors: Lenient<Vec<Lenient<String>>>,
    usage: Lenient<JsonObject<Counts>>,
    total_cost_usd: Lenient<f64>,
    message: Lenient<JsonObject<Message>>,
    event: Lenient<JsonObject<StreamEvent>>,
    rate_limit_info: Lenient<JsonObject<RateLimit>>,
    permission_denials: Lenient<Vec<Lenient<JsonObject<Denial>>>>,
    compact_metadata: Lenient<JsonObject<CompactMetadata>>,
    pub(crate) compact_result: Lenient<String>,
    pub(crate) compact_error: Lenient<String>,
    pub(crate) trigger: Lenient<String>,
    response: Lenient<JsonObject<ControlResponse>>,
}

/// The token counts of a `result`'s `usage`.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Counts {
    input_tokens: Lenient<u64>,
    output_tokens: Lenient<u64>,
    cache_read_input_tokens: Lenient<u64>,
    cache_creation_input_tokens: Lenient<u64>,
}

/// The running spend a `result` reports.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct UsageCounts {
    pub(crate) input: u64,
    pub(crate) output: u64,
    pub(crate) cache_read: u64,
    pub(crate) cache_write: u64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Message {
    content: Lenient<Vec<Lenient<JsonObject<Block>>>>,
}

/// One content block of a message.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Block {
    #[serde(rename = "type")]
    kind: Lenient<String>,
    name: Lenient<String>,
    text: Lenient<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct StreamEvent {
    delta: Lenient<JsonObject<Delta>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Delta {
    text: Lenient<String>,
}

/// What a `rate_limit_event` says of the account's window.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct RateLimit {
    #[serde(rename = "rateLimitType")]
    pub(crate) window: Lenient<String>,
    pub(crate) utilization: Lenient<f64>,
    #[serde(rename = "resetsAt")]
    pub(crate) resets_at: Lenient<i64>,
    pub(crate) status: Lenient<String>,
}

/// One call a `result` lists under `permission_denials`.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Denial {
    tool_name: Lenient<String>,
    tool_input: Lenient<JsonObject<Target>>,
}

/// The members of a refused call's input that say what it reached, in the order they are tried.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Target {
    file_path: Lenient<String>,
    notebook_path: Lenient<String>,
    path: Lenient<String>,
    command: Lenient<String>,
    url: Lenient<String>,
    pattern: Lenient<String>,
}

/// A call a turn's permission rules refused, as the event reports it.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub(crate) struct DeniedCall<'a> {
    pub(crate) tool: &'a str,
    pub(crate) target: Option<&'a str>,
}

/// A `system/compact_boundary`'s `compact_metadata`.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct CompactMetadata {
    pub(crate) trigger: Lenient<String>,
    pub(crate) pre_tokens: Lenient<u64>,
    pub(crate) post_tokens: Lenient<u64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ControlResponse {
    subtype: Lenient<String>,
    error: Lenient<String>,
}

impl StreamLine {
    /// The line's `type`, when it has one that is text.
    pub(crate) fn kind_text(&self) -> Option<&str> {
        self.kind.text()
    }

    /// The `usage` and `total_cost_usd` of a `result`: `None` when it has neither member.
    pub(crate) fn spend(&self) -> Option<(UsageCounts, Option<f64>)> {
        let cost = self.total_cost_usd.copied();
        if !self.usage.is_present() && cost.is_none() {
            return None;
        }
        let counts = member(&self.usage);
        let count = |read: fn(&Counts) -> &Lenient<u64>| {
            counts.and_then(|counts| read(counts).copied()).unwrap_or(0)
        };
        Some((
            UsageCounts {
                input: count(|counts| &counts.input_tokens),
                output: count(|counts| &counts.output_tokens),
                cache_read: count(|counts| &counts.cache_read_input_tokens),
                cache_write: count(|counts| &counts.cache_creation_input_tokens),
            },
            cost,
        ))
    }

    /// The `errors` of a `result`: its members that are text.
    pub(crate) fn error_texts(&self) -> Vec<&str> {
        self.errors
            .get()
            .into_iter()
            .flatten()
            .filter_map(Lenient::text)
            .collect()
    }

    fn blocks(&self) -> impl Iterator<Item = &Lenient<JsonObject<Block>>> {
        member(&self.message)
            .and_then(|message| message.content.get())
            .into_iter()
            .flatten()
    }

    /// The content blocks of an `assistant` message as (type, name): a member that is no object
    /// has neither.
    pub(crate) fn block_kinds(&self) -> Vec<(Option<&str>, Option<&str>)> {
        self.blocks()
            .map(|block| match member(block) {
                Some(block) => (block.kind.text(), block.name.text()),
                None => (None, None),
            })
            .collect()
    }

    /// The text a line carries: the `result`, else the first content block's, else the delta's.
    pub(crate) fn text(&self) -> Option<&str> {
        self.result
            .text()
            .or_else(|| {
                self.blocks()
                    .next()
                    .and_then(member)
                    .and_then(|block| block.text.text())
            })
            .or_else(|| {
                member(&self.event)
                    .and_then(|event| member(&event.delta))
                    .and_then(|delta| delta.text.text())
            })
    }

    /// The rate limit window of a `rate_limit_event`: `None` without a `rate_limit_info`, an
    /// empty window when it is not an object.
    pub(crate) fn rate_limit(&self) -> Option<&RateLimit> {
        static NONE: std::sync::OnceLock<RateLimit> = std::sync::OnceLock::new();
        self.rate_limit_info.is_present().then(|| {
            member(&self.rate_limit_info).unwrap_or_else(|| NONE.get_or_init(RateLimit::default))
        })
    }

    /// The calls a `result` lists under `permission_denials`, as the tool and the target;
    /// `None` when it lists no array.
    pub(crate) fn denied_calls(&self) -> Option<Vec<DeniedCall<'_>>> {
        let denials = self.permission_denials.get()?;
        Some(
            denials
                .iter()
                .filter_map(|denial| {
                    let denial = member(denial)?;
                    let tool = denial.tool_name.text()?;
                    let target = member(&denial.tool_input).and_then(|input| {
                        [
                            &input.file_path,
                            &input.notebook_path,
                            &input.path,
                            &input.command,
                            &input.url,
                            &input.pattern,
                        ]
                        .into_iter()
                        .find_map(Lenient::text)
                    });
                    Some(DeniedCall { tool, target })
                })
                .collect(),
        )
    }

    /// The `compact_metadata` of a compaction, empty when the line has none.
    pub(crate) fn compaction(&self) -> &CompactMetadata {
        static NONE: std::sync::OnceLock<CompactMetadata> = std::sync::OnceLock::new();
        member(&self.compact_metadata).unwrap_or_else(|| NONE.get_or_init(CompactMetadata::default))
    }

    /// The error a `control_response` answers with, when it is one: `Some(reason)`, the reason
    /// being the one it gives or "no reason given".
    pub(crate) fn control_refusal(&self) -> Option<&str> {
        let response = member(&self.response)?;
        (response.subtype.text() == Some("error"))
            .then(|| response.error.text().unwrap_or("no reason given"))
    }
}

/// Claude Code's answer to the `initialize` request.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct InitializeAnswer {
    #[serde(rename = "type")]
    kind: Lenient<String>,
    response: Lenient<JsonObject<Answered>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Answered {
    subtype: Lenient<String>,
    request_id: Lenient<String>,
    response: Lenient<JsonObject<Listing>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Listing {
    models: Lenient<Vec<Lenient<JsonObject<ListedModel>>>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListedModel {
    pub(crate) value: Lenient<String>,
    pub(crate) resolved_model: Lenient<String>,
    pub(crate) display_name: Lenient<String>,
    pub(crate) description: Lenient<String>,
    pub(crate) supports_effort: Lenient<bool>,
    pub(crate) supported_effort_levels: Lenient<Vec<Lenient<String>>>,
}

impl InitializeAnswer {
    pub(crate) fn answers(&self, id: &str) -> bool {
        self.kind.text() == Some("control_response")
            && member(&self.response).and_then(|answer| answer.request_id.text()) == Some(id)
    }

    /// Whether Claude Code answered the request with `success`.
    pub(crate) fn succeeded(&self) -> bool {
        member(&self.response).is_some_and(|answer| answer.subtype.text() == Some("success"))
    }

    pub(crate) fn models(&self) -> Option<impl Iterator<Item = &ListedModel>> {
        let listing = member(&member(&self.response)?.response)?;
        Some(listing.models.get()?.iter().filter_map(member))
    }
}
