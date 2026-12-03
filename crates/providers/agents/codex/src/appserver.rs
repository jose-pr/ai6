//! What this handler reads of the Codex app server's messages, and what it writes to it: the
//! members it uses, each read leniently (a member of another type than the one used is as good as
//! absent), and nothing else of the message.

use std::marker::PhantomData;

use serde::Deserialize;
use serde::de::{Deserializer, IgnoredAny, MapAccess, Visitor, value::MapAccessDeserializer};

/// A member read when it has the type `T`; of another type it is as good as absent, whereas
/// [`Lenient::is_present`] still says the message had it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Lenient<T> {
    present: bool,
    held: Option<T>,
}

impl<T> Default for Lenient<T> {
    fn default() -> Self {
        Self {
            present: false,
            held: None,
        }
    }
}

impl<T> Lenient<T> {
    /// The member, when the message had it as a `T`.
    pub(crate) fn read(&self) -> Option<&T> {
        self.held.as_ref()
    }

    /// Whether the message had the member, of whatever type.
    pub(crate) fn is_present(&self) -> bool {
        self.present
    }
}

impl<T: Copy> Lenient<T> {
    pub(crate) fn copied(&self) -> Option<T> {
        self.held
    }
}

impl Lenient<String> {
    pub(crate) fn text(&self) -> Option<&str> {
        self.held.as_deref()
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
                held: Some(read),
            },
            Read::Other(_) => Self {
                present: true,
                held: None,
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

/// A member that is there and is not `null`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Given;

impl<'de> Deserialize<'de> for Given {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct NotNull;
        impl<'de> Visitor<'de> for NotNull {
            type Value = Given;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("anything but null")
            }

            fn visit_none<E: serde::de::Error>(self) -> Result<Given, E> {
                Err(E::invalid_type(serde::de::Unexpected::Option, &self))
            }

            fn visit_unit<E: serde::de::Error>(self) -> Result<Given, E> {
                Err(E::invalid_type(serde::de::Unexpected::Unit, &self))
            }

            fn visit_some<D: Deserializer<'de>>(self, inner: D) -> Result<Given, D::Error> {
                IgnoredAny::deserialize(inner).map(|_| Given)
            }
        }
        deserializer.deserialize_option(NotNull)
    }
}

/// One message of the app server: a notification, a request or an answer.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Message {
    method: Lenient<String>,
    id: Lenient<String>,
    params: Lenient<JsonObject<Params>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Params {
    item: Lenient<JsonObject<Item>>,
    #[serde(rename = "tokenUsage")]
    token_usage: Lenient<JsonObject<TokenUsage>>,
    turn: Lenient<JsonObject<Turn>>,
    error: Lenient<JsonObject<Failure>>,
    #[serde(rename = "rateLimits")]
    rate_limits: Lenient<JsonObject<RateLimits>>,
    delta: Lenient<String>,
}

/// A thread item of `item/started` and `item/completed`.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Item {
    #[serde(rename = "type")]
    kind: Lenient<String>,
    id: Lenient<String>,
    command: Lenient<String>,
    text: Lenient<String>,
    tool: Lenient<String>,
    server: Lenient<String>,
    changes: Lenient<Vec<Lenient<JsonObject<Change>>>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Change {
    path: Lenient<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct TokenUsage {
    last: Lenient<JsonObject<Counts>>,
}

/// The tokens of the thread's latest request.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Counts {
    #[serde(rename = "inputTokens")]
    input: Lenient<u64>,
    #[serde(rename = "cachedInputTokens")]
    cached_input: Lenient<u64>,
    #[serde(rename = "outputTokens")]
    output: Lenient<u64>,
    #[serde(rename = "totalTokens")]
    total: Lenient<u64>,
}

impl Counts {
    pub(crate) fn input(&self) -> u64 {
        self.input.copied().unwrap_or(0)
    }

    pub(crate) fn cached_input(&self) -> u64 {
        self.cached_input.copied().unwrap_or(0)
    }

    pub(crate) fn output(&self) -> u64 {
        self.output.copied().unwrap_or(0)
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Turn {
    error: Lenient<JsonObject<Failure>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Failure {
    message: Lenient<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RateLimits {
    primary: Lenient<JsonObject<Window>>,
    secondary: Lenient<JsonObject<Window>>,
}

/// One quota window of an `account/rateLimits/updated` notification.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Window {
    #[serde(rename = "windowDurationMins")]
    duration_mins: Lenient<serde_json::Number>,
    #[serde(rename = "usedPercent")]
    used_percent: Lenient<f64>,
    #[serde(rename = "resetsAt")]
    resets_at: Lenient<serde_json::Number>,
}

impl Window {
    /// The length of the window in minutes, as a signed number.
    pub(crate) fn minutes(&self) -> Option<i64> {
        self.duration_mins
            .read()
            .and_then(serde_json::Number::as_i64)
    }

    /// The length of the window in minutes, as an unsigned number.
    pub(crate) fn unsigned_minutes(&self) -> Option<u64> {
        self.duration_mins
            .read()
            .and_then(serde_json::Number::as_u64)
    }

    pub(crate) fn used_percent(&self) -> Option<f64> {
        self.used_percent.copied()
    }

    /// When the window resets, in Unix seconds.
    pub(crate) fn resets_at(&self) -> Option<i64> {
        self.resets_at.read().and_then(serde_json::Number::as_i64)
    }
}

/// The two windows the account reports, in the order they are read.
pub(crate) const WINDOWS: [&str; 2] = ["primary", "secondary"];

impl Message {
    /// The method, when it is text.
    pub(crate) fn method(&self) -> Option<&str> {
        self.method.text()
    }

    /// Whether the message has a `method`, of whatever type: no method is an answer to one of the
    /// driver's own requests.
    pub(crate) fn has_method(&self) -> bool {
        self.method.is_present()
    }

    /// Whether the message has an `id`: it is a request the app server waits on.
    pub(crate) fn has_id(&self) -> bool {
        self.id.is_present()
    }

    fn params(&self) -> Option<&Params> {
        self.params.read().map(|params| &params.0)
    }

    /// The item of an `item/started` or `item/completed`, when it is an object.
    pub(crate) fn item(&self) -> Option<&Item> {
        self.params()
            .and_then(|params| params.item.read())
            .map(|item| &item.0)
    }

    pub(crate) fn item_kind(&self) -> Option<&str> {
        self.item().and_then(|item| item.kind.text())
    }

    /// The text a notification carries: the delta, else the item's.
    pub(crate) fn text(&self) -> Option<&str> {
        self.params()
            .and_then(|params| params.delta.text())
            .or_else(|| self.item().and_then(|item| item.text.text()))
    }

    /// The tokens of the thread's latest request, `None` when the message does not say; an
    /// empty count when it says it and it is not an object.
    pub(crate) fn last_counts(&self) -> Option<&Counts> {
        static NONE: std::sync::OnceLock<Counts> = std::sync::OnceLock::new();
        let last = &self
            .params()?
            .token_usage
            .read()
            .map(|usage| &usage.0)?
            .last;
        last.is_present().then(|| {
            last.read()
                .map(|last| &last.0)
                .unwrap_or_else(|| NONE.get_or_init(Counts::default))
        })
    }

    /// The total the thread's latest request held, when the message says it.
    pub(crate) fn context_tokens(&self) -> Option<u64> {
        self.last_counts().and_then(|counts| counts.total.copied())
    }

    /// Why a turn that ended did not do what was asked, as the app server says it: the turn's
    /// error, else the message's own. The first of them that is there decides, whatever it holds.
    pub(crate) fn failure_text(&self) -> Option<&str> {
        let params = self.params()?;
        let turn = params
            .turn
            .read()
            .and_then(|turn| turn.0.error.read())
            .map(|error| &error.0.message);
        let own = params.error.read().map(|error| &error.0.message);
        turn.filter(|message| message.is_present())
            .or(own.filter(|message| message.is_present()))
            .and_then(Lenient::text)
    }

    /// One of the account's quota windows, when the notification has it as an object.
    pub(crate) fn window(&self, position: &str) -> Option<&Window> {
        let limits = self.params()?.rate_limits.read()?;
        let window = match position {
            "primary" => &limits.0.primary,
            "secondary" => &limits.0.secondary,
            _ => return None,
        };
        window.read().map(|window| &window.0)
    }
}

impl Item {
    pub(crate) fn kind(&self) -> Option<&str> {
        self.kind.text()
    }

    pub(crate) fn id(&self) -> Option<&str> {
        self.id.text()
    }

    pub(crate) fn command(&self) -> Option<&str> {
        self.command.text()
    }

    pub(crate) fn tool(&self) -> Option<&str> {
        self.tool.text()
    }

    pub(crate) fn server(&self) -> Option<&str> {
        self.server.text()
    }

    /// The paths of a file change's changes that have one.
    pub(crate) fn change_paths(&self) -> Vec<String> {
        self.changes
            .read()
            .into_iter()
            .flatten()
            .filter_map(|change| change.read())
            .filter_map(|change| change.0.path.text())
            .map(str::to_owned)
            .collect()
    }
}

/// What an approval request says of itself, beside the tool call the driver derives from it.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Details {
    method: Lenient<String>,
    kind: Lenient<String>,
    #[serde(rename = "itemId")]
    item_id: Lenient<String>,
    #[serde(rename = "grantRoot")]
    grant_root: Lenient<Given>,
    #[serde(rename = "turnId")]
    turn_id: Lenient<String>,
}

impl Details {
    pub(crate) fn method(&self) -> Option<&str> {
        self.method.text()
    }

    pub(crate) fn kind(&self) -> Option<&str> {
        self.kind.text()
    }

    pub(crate) fn item_id(&self) -> Option<&str> {
        self.item_id.text()
    }

    /// Whether the request asks to widen where the thread writes.
    pub(crate) fn grants_a_root(&self) -> bool {
        self.grant_root.read().is_some()
    }

    pub(crate) fn turn_id(&self) -> Option<&str> {
        self.turn_id.text()
    }
}

/// The input of a command approval's tool call.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct CommandInput {
    command: Lenient<String>,
    cwd: Lenient<String>,
}

impl CommandInput {
    pub(crate) fn command(&self) -> Option<&str> {
        self.command.text()
    }

    pub(crate) fn cwd(&self) -> Option<&str> {
        self.cwd.text()
    }
}

/// A listing reply. A nonnumeric, non-null id still belongs to some other request.
#[derive(Debug, Default, Deserialize)]
#[serde(default, bound(deserialize = "T: Default + Deserialize<'de>"))]
pub(crate) struct Reply<T> {
    id: Option<Lenient<u64>>,
    result: Lenient<JsonObject<T>>,
    error: Lenient<JsonObject<Failure>>,
}

impl<T> Reply<T> {
    pub(crate) fn answers(&self, id: u64) -> bool {
        self.id.as_ref().and_then(Lenient::copied) == Some(id)
    }

    pub(crate) fn is_unidentified_error(&self) -> bool {
        self.id.is_none() && self.error.read().is_some()
    }

    pub(crate) fn result(&self) -> Option<&T> {
        self.result.read().map(|object| &object.0)
    }
}

/// The members of an `initialize` result the handler reads.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Initialized {
    #[serde(rename = "userAgent")]
    user_agent: Lenient<String>,
}

impl Initialized {
    pub(crate) fn version(&self) -> Option<&str> {
        let (_, tail) = self.user_agent.text()?.split_once('/')?;
        tail.split_whitespace().next()
    }
}

/// The members of a `model/list` result the handler reads.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct ModelList {
    data: Lenient<Vec<Lenient<JsonObject<ListedModel>>>>,
}

impl ModelList {
    pub(crate) fn models(&self) -> Option<impl Iterator<Item = &ListedModel>> {
        Some(
            self.data
                .read()?
                .iter()
                .filter_map(|model| model.read().map(|object| &object.0)),
        )
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct ListedModel {
    pub(crate) model: Lenient<String>,
    pub(crate) id: Lenient<String>,
    pub(crate) hidden: Lenient<bool>,
    pub(crate) display_name: Lenient<String>,
    pub(crate) description: Lenient<String>,
    pub(crate) supported_reasoning_efforts: Lenient<Vec<Lenient<JsonObject<ListedEffort>>>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct ListedEffort {
    pub(crate) reasoning_effort: Lenient<String>,
}

/// The answer to `thread/list`.
pub(crate) type ThreadList = Reply<ThreadPage>;

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct ThreadPage {
    data: Lenient<Vec<Lenient<JsonObject<Thread>>>>,
    #[serde(rename = "nextCursor")]
    next_cursor: Lenient<String>,
}

/// One thread of the list.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Thread {
    id: Lenient<String>,
    name: Lenient<String>,
    preview: Lenient<String>,
    cwd: Lenient<String>,
    #[serde(rename = "updatedAt")]
    updated_at: Lenient<Time>,
}

/// A time as the app server wrote it: Unix seconds or text.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum Time {
    Text(String),
    Seconds(serde_json::Number),
}

impl Thread {
    pub(crate) fn id(&self) -> Option<&str> {
        self.id.text()
    }

    /// The thread's name, else its preview; nothing when that is empty.
    pub(crate) fn title(&self) -> Option<&str> {
        self.name
            .text()
            .or(self.preview.text())
            .filter(|title| !title.is_empty())
    }

    pub(crate) fn directory(&self) -> Option<&str> {
        self.cwd.text()
    }

    pub(crate) fn updated_at(&self) -> Option<String> {
        self.updated_at.read().map(|time| match time {
            Time::Text(text) => text.clone(),
            Time::Seconds(seconds) => seconds.to_string(),
        })
    }
}

impl ThreadList {
    /// The threads of the answer, when it has a list of them.
    pub(crate) fn threads(&self) -> Option<Vec<&Thread>> {
        let data = self.result()?.data.read()?;
        Some(
            data.iter()
                .filter_map(|thread| thread.read())
                .map(|thread| &thread.0)
                .collect(),
        )
    }

    /// What the app server said when it gave no list.
    pub(crate) fn refusal(&self) -> Option<&str> {
        self.error.read().and_then(|error| error.0.message.text())
    }

    /// Whether the app server has more threads than the page.
    pub(crate) fn has_more(&self) -> bool {
        self.result()
            .and_then(|listed| listed.next_cursor.text())
            .is_some_and(|cursor| !cursor.is_empty())
    }
}

/// A request to the app server.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct Request<P> {
    id: u64,
    method: &'static str,
    params: P,
}

impl<P> Request<P> {
    pub(crate) fn new(id: u64, method: &'static str, params: P) -> Self {
        Self { id, method, params }
    }
}

/// A notification to the app server.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct Notification<P> {
    method: &'static str,
    params: P,
}

impl<P> Notification<P> {
    pub(crate) fn new(method: &'static str, params: P) -> Self {
        Self { method, params }
    }
}

/// Parameters with no member.
#[derive(Debug, Clone, Copy, serde::Serialize)]
pub(crate) struct Empty {}

/// The parameters of `initialize`.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct Initialize {
    #[serde(rename = "clientInfo")]
    client_info: ClientInfo,
    capabilities: Empty,
}

#[derive(Debug, Clone, serde::Serialize)]
struct ClientInfo {
    name: &'static str,
    version: &'static str,
}

impl Initialize {
    pub(crate) fn new(name: &'static str, version: &'static str) -> Self {
        Self {
            client_info: ClientInfo { name, version },
            capabilities: Empty {},
        }
    }
}

/// The parameters of a request that names a thread and nothing else.
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct OfThread<'a> {
    #[serde(rename = "threadId")]
    thread_id: &'a str,
}

impl<'a> OfThread<'a> {
    pub(crate) fn new(thread_id: &'a str) -> Self {
        Self { thread_id }
    }
}

/// What a thread starts with besides its model: its sandbox, when it asks before it acts and its
/// configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct ThreadPolicy {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) sandbox: Option<&'static str>,
    #[serde(rename = "approvalPolicy", skip_serializing_if = "Option::is_none")]
    pub(crate) approval_policy: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) config: Option<ThreadConfig>,
}

/// The thread configuration the handler sets.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct ThreadConfig {
    pub(crate) web_search: &'static str,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn details(text: &str) -> Details {
        let object: JsonObject<Details> = serde_json::from_str(text).unwrap();
        object.0
    }

    #[test]
    fn a_root_is_granted_by_any_member_that_is_not_null() {
        assert!(!details(r#"{}"#).grants_a_root());
        assert!(!details(r#"{"grantRoot":null}"#).grants_a_root());
        for given in ["\"/x\"", "{}", "[]", "0", "false", "\"\""] {
            assert!(
                details(&format!(r#"{{"grantRoot":{given}}}"#)).grants_a_root(),
                "{given}"
            );
        }
    }

    #[test]
    fn an_approval_reads_the_members_it_names_and_no_others() {
        let held = details(
            r#"{"method":"item/commandExecution/requestApproval","kind":"writeStdin","itemId":"i","turnId":"t","grantRoot":null,"other":1}"#,
        );
        assert_eq!(
            (held.method(), held.kind(), held.item_id(), held.turn_id()),
            (
                Some("item/commandExecution/requestApproval"),
                Some("writeStdin"),
                Some("i"),
                Some("t")
            )
        );
        let wrong = details(r#"{"method":7,"kind":[],"itemId":{},"turnId":null}"#);
        assert_eq!(
            (
                wrong.method(),
                wrong.kind(),
                wrong.item_id(),
                wrong.turn_id()
            ),
            (None, None, None, None)
        );
        assert!(serde_json::from_str::<JsonObject<Details>>("[\"x\"]").is_err());
    }

    #[test]
    fn a_times_seconds_and_text_are_both_text() {
        let list: ThreadList = serde_json::from_str(
            r#"{"result":{"data":[{"id":"a","updatedAt":1790000000},{"id":"b","updatedAt":"yesterday"},{"id":"c","updatedAt":true}]}}"#,
        )
        .unwrap();
        let times: Vec<_> = list
            .threads()
            .unwrap()
            .into_iter()
            .map(Thread::updated_at)
            .collect();
        assert_eq!(
            times,
            [
                Some("1790000000".to_owned()),
                Some("yesterday".to_owned()),
                None
            ]
        );
    }
}
