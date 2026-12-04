//! Pages Moneypenny publishes and how they are served.
//!
//! A page is what she makes for the person to open in a browser tab outside Outer Office: a
//! dashboard reading live data, a report (a snapshot) or one file. The gateway keeps pages in
//! a [`PageStore`] (a directory, so remembered pages outlive a restart), serves each at its own
//! address (`{base}/p/{id}/`) to its person and whom they share it with, every request naming its
//! viewer by the gateway's page authenticator or the page cookie, or to anyone through a public
//! link (`{base}/s/{token}/`) the person makes, and never lets a page act as the app: every page
//! response carries a CSP `sandbox` without `allow-same-origin`, so the page is an opaque
//! origin, and `/v1` answers no cross-origin request. A page is shown in the gateway's own
//! frame under a classification bar that says who made it and when it expires.
//!
//! Quotas and options are `[assistant.pages]` in the roster's `assistant` record, read at each
//! use, so an administrator's change applies to the next publish.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ai6::{AssistantPageFile, AssistantPageLimits, PageNetwork, Person};
use axum::Extension;
use axum::extract::{ConnectInfo, Path as UrlPath, Query, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_SECURITY_POLICY, CONTENT_TYPE, LOCATION, ORIGIN,
    REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use coqui_acp_api::{jsonrpc::Carried, mcp::ToolCall};
use coqui_peer::PeerId;
use guatiao::{FromValue, Schema};
use serde::{Deserialize, Serialize};
#[cfg(test)]
use serde_json::{Value, json};
use sha2::Sha256;
use tokio::sync::Notify;

use super::tools;
use crate::Gateway;
use crate::page_access::{self, Connection, NoViewer};
use crate::tls::ClientCertificates;

// ---------------------------------------------------------------------------------------
// What a page is
// ---------------------------------------------------------------------------------------

/// The scope every page audit record is made under.
pub(crate) const RESOURCE: &str = "config:assistant";

/// Where a page's top-level files read its feeds, `data/NAME`: no file of a page is under it.
pub(crate) const FEEDS_DIR: &str = "data/";

use ai6::wire::OpaqueJson;
use ai6::wire::assistant_events::PageEntry;
pub(crate) use ai6::wire::assistant_events::PageKind as Kind;

/// A live read a dashboard declares: the page asks for `data/{name}` and the gateway runs
/// the read tool `tool` with the fixed `input` as the page's viewer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub(crate) struct Feed {
    /// What the page asks for as data/NAME.
    pub(crate) name: String,
    /// A read tool.
    pub(crate) tool: String,
    /// Its fixed input.
    input: FeedArguments,
}

/// The arguments of the read tool named by a feed, decoded by that tool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
struct FeedArguments(Carried);

impl FromValue for FeedArguments {
    const KINDS: guatiao::Kinds = guatiao::Kinds::MAP;

    fn from_value(input: &guatiao::Value) -> Result<Self, guatiao::MapError> {
        <&guatiao::Map>::try_from(input)?;
        Ok(Self(Carried::new(input.clone())))
    }
}

impl Schema for FeedArguments {
    fn kind(alloc: guatiao::Alloc) -> guatiao::schema::KindBuilder {
        use guatiao::schema::{Extras as _, KindBuilder, vocab};
        KindBuilder::any_in(alloc).extra(
            vocab::TYPE,
            guatiao::Text::new_in(alloc, vocab::TYPE_OBJECT).map(guatiao::Value::from),
        )
    }
}

impl Feed {
    fn call(&self) -> ToolCall {
        ToolCall::raw(&self.tool, self.input.0.clone())
    }

    fn input_json(&self) -> String {
        serde_json::to_string(&self.input).expect("a dashboard feed's input is JSON")
    }
}

/// The read arguments that determine the scope a feed may serve.
#[derive(FromValue)]
struct FeedScopeArgs {
    operation_id: Option<String>,
    scope: Option<String>,
    subject: Option<String>,
    action: Option<String>,
    resource: Option<String>,
}

/// One stored file of a page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FileMeta {
    pub(crate) path: String,
    pub(crate) bytes: u64,
    pub(crate) sha256: String,
}

/// A page's record, `{id}/meta.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Page {
    pub(crate) id: String,
    pub(crate) person_id: String,
    pub(crate) conversation_id: String,
    pub(crate) kind: Kind,
    pub(crate) title: String,
    /// The first file shown.
    pub(crate) entry: String,
    pub(crate) files: Vec<FileMeta>,
    pub(crate) bytes: u64,
    pub(crate) created_at: f64,
    /// When it goes; `None` once the person remembers it.
    pub(crate) expires_at: Option<f64>,
    pub(crate) feeds: Vec<Feed>,
    /// Subjects the person shares it with.
    #[serde(default)]
    pub(crate) shares: Vec<String>,
    /// The token of its public link (`{base}/s/{token}/`), while the person keeps one. It sits
    /// beside the files it opens, so keeping it here exposes nothing they do not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) public: Option<String>,
    /// The people other than its person who confirmed that this page reads their data through
    /// its feeds. A replace starts the list again, since the feeds may be others.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) feed_readers: Vec<String>,
    /// What the conversation she made it in held when she made it: the Reports an exposed Run
    /// wrote that she had read (`report:ID`). A page made after reading them is marked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) marks: Vec<String>,
}

impl Page {
    pub(crate) fn entry(&self) -> PageEntry {
        PageEntry {
            id: self.id.clone(),
            kind: self.kind,
            title: self.title.clone(),
            bytes: self.bytes,
            expires_at: self.expires_at,
            feeds: self.feeds.iter().map(|feed| feed.name.clone()).collect(),
            marks: self.marks.clone(),
            shares: self.shares.clone(),
            public: self.public.is_some(),
        }
    }

    /// How the app and her `pages` tool list it to its person, with whom it is shared.
    pub(crate) fn summary(&self) -> PageSummary {
        PageSummary {
            shares: Some(self.shares.clone()),
            public: Some(self.public.is_some()),
            ..self.common()
        }
    }

    /// [`summary`](Self::summary) with the address of its public link, under `base`.
    pub(crate) fn summary_with_link(&self, base: &str) -> PageSummary {
        PageSummary {
            public_url: self
                .public
                .as_ref()
                .map(|token| format!("{base}/s/{token}/")),
            ..self.summary()
        }
    }

    /// How it is listed to `viewer`: its person sees [`summary`](Self::summary); anyone it is
    /// shared with sees whose it is, and not whom else it is shared with.
    pub(crate) fn summary_for(&self, viewer: &str) -> PageSummary {
        if viewer == self.person_id {
            return self.summary();
        }
        PageSummary {
            shared_by: Some(self.person_id.clone()),
            ..self.common()
        }
    }

    fn common(&self) -> PageSummary {
        PageSummary {
            id: self.id.clone(),
            kind: self.kind.as_str(),
            title: self.title.clone(),
            bytes: self.bytes,
            expires_at: self.expires_at,
            feeds: self.feeds.iter().map(|feed| feed.name.clone()).collect(),
            marks: self.marks.clone(),
            shares: None,
            public: None,
            public_url: None,
            shared_by: None,
        }
    }
}

/// A page as the app and her `pages` tool list it. A listing to the person it is shared with
/// names whose it is and leaves out whom else it is shared with.
#[derive(Debug, Serialize)]
pub(crate) struct PageSummary {
    id: String,
    kind: &'static str,
    title: String,
    bytes: u64,
    expires_at: Option<f64>,
    feeds: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    marks: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shares: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    public: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    public_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shared_by: Option<String>,
}

/// A share's kind and ID: `person:`, `group:` or `account:` (as the access policy names people),
/// `compartment:{id}` (the people read into it) or `operation:{id}` (the people who hold
/// `mission.read` there). The ID is 1 to 256 bytes without control characters.
pub(crate) fn share_subject(text: &str) -> Option<(&str, &str)> {
    let (kind, id) = text.split_once(':')?;
    let known = matches!(
        kind,
        "person" | "group" | "account" | "compartment" | "operation"
    );
    (known && !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control))
        .then_some((kind, id))
}

// ---------------------------------------------------------------------------------------
// Formats
// ---------------------------------------------------------------------------------------

/// How a file is served, from its extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Serve {
    Html,
    Markdown,
    /// UTF-8 text with this content type.
    Text(&'static str),
    /// A bundle asset with this content type.
    Asset(&'static str),
    /// Anything else: offered as a download, never rendered.
    Attachment,
}

/// The one table of formats.
pub(crate) fn classify(path: &str) -> Serve {
    let extension = path
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "html" | "htm" => Serve::Html,
        "md" | "markdown" => Serve::Markdown,
        "txt" | "log" => Serve::Text("text/plain; charset=utf-8"),
        "csv" => Serve::Text("text/csv; charset=utf-8"),
        "json" => Serve::Text("application/json; charset=utf-8"),
        "svg" => Serve::Asset("image/svg+xml"),
        "js" | "mjs" => Serve::Asset("text/javascript; charset=utf-8"),
        "css" => Serve::Asset("text/css; charset=utf-8"),
        "png" => Serve::Asset("image/png"),
        "jpg" | "jpeg" => Serve::Asset("image/jpeg"),
        "gif" => Serve::Asset("image/gif"),
        "webp" => Serve::Asset("image/webp"),
        "ico" => Serve::Asset("image/x-icon"),
        "woff2" => Serve::Asset("font/woff2"),
        "wasm" => Serve::Asset("application/wasm"),
        _ => Serve::Attachment,
    }
}

/// A page path as stored: `/`-separated, no empty part or hidden name (so no `.` or `..`),
/// no backslash or control character, at most 512 bytes and 255 to a part, and nothing a
/// Windows path reads as more than a name inside its directory: no `:` (a drive, as in
/// `D:x`, or a stream), no device name (`CON`, `NUL`, `COM1` and the rest, with or without an
/// extension), no trailing dot or space.
pub(crate) fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 512
        && !path.contains('\\')
        && !path.chars().any(char::is_control)
        && path.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && part.len() <= 255
                && !part.contains(':')
                && !part.ends_with(['.', ' '])
                && !is_device_name(part)
        })
}

/// Whether Windows reads `part` as a device (`CON`, `PRN`, `AUX`, `NUL`, `COM0` to `COM9`,
/// `LPT0` to `LPT9`, `CONIN$`, `CONOUT$`), whatever follows its first dot.
fn is_device_name(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or_default().trim_end();
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        upper.strip_prefix(prefix).is_some_and(|digit| {
            let mut chars = digit.chars();
            matches!(
                (chars.next(), chars.next()),
                (Some('0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}'), None)
            )
        })
    })
}

/// `path`, the `/`-separated name of a page file, under `base`: `None` unless the result is
/// still inside `base` by its components and holds only plain names, which a part such as
/// `D:x` or `C:..` is not on Windows, where joining it replaces or climbs out of `base`.
pub(crate) fn inside(base: &std::path::Path, path: &str) -> Option<PathBuf> {
    let at = path
        .split('/')
        .fold(base.to_path_buf(), |at, part| at.join(part));
    let rest = at.strip_prefix(base).ok()?;
    rest.components()
        .all(|part| matches!(part, std::path::Component::Normal(_)))
        .then_some(at)
}

/// Markdown rendered as a page: tables, strikethrough and task lists; raw HTML is kept, the
/// result being served as any HTML page is.
pub(crate) fn markdown_page(title: &str, source: &str) -> String {
    use pulldown_cmark::{Options, Parser, html};
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut body = String::new();
    html::push_html(&mut body, Parser::new_ext(source, options));
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{}</title>\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><style>{MARKDOWN_STYLE}</style>\
         </head><body><main>{body}</main></body></html>",
        escape(title)
    )
}

const MARKDOWN_STYLE: &str = "body{font:16px/1.55 system-ui,sans-serif;margin:0;color:#1d1d1f;\
background:#fff}main{max-width:50rem;margin:0 auto;padding:1.5rem}table{border-collapse:collapse}\
td,th{border:1px solid #ccc;padding:.3rem .6rem}pre,code{background:#f4f4f6}pre{padding:.8rem;\
overflow:auto}img{max-width:100%}blockquote{margin-left:0;padding-left:1rem;border-left:4px solid #ccc}";

/// `text` safe inside HTML text and quoted attributes.
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// `seconds` (Unix time) as `2026-11-01 12:30 UTC`.
pub(crate) fn utc_text(seconds: f64) -> String {
    // Past the years `time` represents (+-9999) the text shows the last one.
    let at = time::OffsetDateTime::from_unix_timestamp(seconds.max(0.0) as i64).unwrap_or(
        time::OffsetDateTime::new_utc(time::Date::MAX, time::Time::MIDNIGHT),
    );
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02} UTC",
        at.year(),
        u8::from(at.month()),
        at.day(),
        at.hour(),
        at.minute()
    )
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    PeerId::of(bytes).hex()
}

/// `bytes` as unpadded base64url.
fn base64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// 32 random bytes.
fn random_bytes() -> [u8; 32] {
    let mut bytes = [0u8; 32];
    bytes[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    bytes[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    bytes
}

/// 32 random bytes as base64url: a capability token or a page ID suffix.
fn random_token() -> String {
    base64url(&random_bytes())
}

/// The HMAC-SHA256 under `key` of `parts`, each ended by a NUL so no two lists run together.
fn keyed(key: &[u8], parts: &[&str]) -> Vec<u8> {
    use hmac::{KeyInit, Mac};
    let Ok(mut mac) = hmac::Hmac::<Sha256>::new_from_slice(key) else {
        unreachable!("HMAC takes a key of any length")
    };
    for part in parts {
        mac.update(part.as_bytes());
        mac.update(&[0]);
    }
    mac.finalize().into_bytes().to_vec()
}

/// The key at `path`, made of 32 random bytes and written there (owner-only on Unix) when there
/// is none.
fn read_or_make_key(path: &std::path::Path) -> io::Result<Vec<u8>> {
    match std::fs::read(path) {
        Ok(key) if key.len() == 32 => return Ok(key),
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} is not a key of 32 bytes", path.display()),
            ));
        }
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        Err(_) => {}
    }
    let key = random_bytes();
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(path) {
        Ok(mut file) => {
            use std::io::Write as _;
            file.write_all(&key)?;
            file.sync_all()?;
            Ok(key.to_vec())
        }
        // Another gateway on the same directory made it first.
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => std::fs::read(path),
        Err(error) => Err(error),
    }
}

fn now() -> f64 {
    crate::unix_timestamp().unwrap_or(0.0)
}

// ---------------------------------------------------------------------------------------
// The store
// ---------------------------------------------------------------------------------------

/// The key the page cookies and view tokens are made with, in the pages directory: hidden, so no
/// page is ever read from it.
const KEY_FILE: &str = ".key";

/// Files a Station sent for a `publish_page` call, until the call takes them.
struct Staged {
    station: String,
    files: BTreeMap<String, Vec<u8>>,
    bytes: u64,
    at: Instant,
    done: Option<Result<Vec<AssistantPageFile>, String>>,
}

#[derive(Default)]
struct Inner {
    pages: BTreeMap<String, Page>,
    /// Staged uploads by (conversation, call digest).
    staged: HashMap<(String, String), Staged>,
    /// Feed reads in the current minute, by [`viewing`] key.
    reads: HashMap<String, (Instant, u32)>,
    /// Hand-offs not yet used, by the digest of their token. In memory only, so a restart ends
    /// them.
    handoffs: HashMap<String, Handoff>,
    /// A replacement of a shared or public page that waits for its person, by page ID: the page
    /// keeps showing what it showed until they confirm. In memory only, so a restart drops it.
    drafts: HashMap<String, Prepared>,
    /// Why requests were refused, each logged once per page, viewer and reason.
    noted: HashSet<(String, String)>,
    /// What was logged, for the tests to read.
    #[cfg(test)]
    log: Vec<String>,
}

/// What a hand-off's single-use token stands for.
#[derive(Debug, Clone)]
pub(crate) struct Handoff {
    pub(crate) page: String,
    pub(crate) person: String,
    /// The login the page cookie it sets will name, which must still stand when it is used.
    pub(crate) sign_in: String,
    /// The SHA-256 of the nonce the asking browser holds in its hand-off cookie, which spending
    /// the token needs back: a browser another person sent the address to has none. `None`
    /// where the asker held no browser (the desktop app) or pages have an origin of their own.
    pub(crate) binder: Option<String>,
    /// Unix seconds.
    pub(crate) expires: f64,
}

/// The key of one viewer's viewing of one page, which notes and read counts are kept by.
pub(crate) fn viewing(page: &str, viewer: &str) -> String {
    format!("{page} {viewer}")
}

/// The pages on disk, and the uploads and counters in memory.
pub(crate) struct PageStore {
    dir: PathBuf,
    /// The key view tokens and page cookies are made with, kept in the pages directory.
    key: Vec<u8>,
    state: Mutex<Inner>,
    staged: Notify,
    sweeping: std::sync::atomic::AtomicBool,
}

impl std::fmt::Debug for PageStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PageStore")
            .field("dir", &self.dir)
            .finish_non_exhaustive()
    }
}

/// A page checked against the quotas and written aside, not yet in the store: the audit
/// record comes between [`PageStore::prepare`] and [`PageStore::commit`].
#[derive(Debug)]
pub(crate) struct Prepared {
    pub(crate) page: Page,
    temp: PathBuf,
}

impl Prepared {
    /// What the person is shown and confirms of it: a digest of the title, entry, files and
    /// feeds, which a confirmation must name.
    pub(crate) fn digest(&self) -> String {
        let what = (
            &self.page.title,
            &self.page.entry,
            &self.page.files,
            &self.page.feeds,
        );
        sha256_hex(serde_json::to_string(&what).unwrap_or_default().as_bytes())
    }

    /// Takes over whom `current`, the page this one replaces, is shared with now and its public
    /// link, which the person may have changed while this waited.
    fn rebase(&mut self, current: &Page) -> io::Result<()> {
        self.page.shares.clone_from(&current.shares);
        self.page.public.clone_from(&current.public);
        std::fs::write(
            self.temp.join("meta.json"),
            serde_json::to_vec_pretty(&self.page).map_err(io::Error::other)?,
        )
    }
}

impl PageStore {
    /// Opens `dir`, created private (`0700` on Unix), reading each page's record and the key,
    /// which it makes the first time.
    ///
    /// # Errors
    ///
    /// The directory cannot be made or read, or the key cannot be read or made.
    pub(crate) fn open(dir: PathBuf) -> io::Result<Self> {
        std::fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }
        let mut pages = BTreeMap::new();
        for entry in std::fs::read_dir(&dir)?.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.contains(".tmp-") {
                // A publish that never finished.
                let _ = std::fs::remove_dir_all(entry.path());
                continue;
            }
            let Ok(text) = std::fs::read(entry.path().join("meta.json")) else {
                continue;
            };
            if let Ok(page) = serde_json::from_slice::<Page>(&text)
                && page.id == name
            {
                pages.insert(page.id.clone(), page);
            }
        }
        let key = read_or_make_key(&dir.join(KEY_FILE))?;
        Ok(Self {
            dir,
            key,
            state: Mutex::new(Inner {
                pages,
                ..Inner::default()
            }),
            staged: Notify::new(),
            sweeping: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// The keyed digest of `parts` under the store's key, as base64url.
    pub(crate) fn keyed_text(&self, parts: &[&str]) -> String {
        base64url(&keyed(&self.key, parts))
    }

    /// The view token the frame of `page` names for `viewer`, with `network`, until `expires`
    /// (Unix seconds): `{expires}.{network}.{mark}`, its end in Unix milliseconds. It names the page's files and feeds and
    /// opens nothing by itself; it ties those requests to the frame its viewer was shown, which
    /// another site cannot know.
    pub(crate) fn view_token(
        &self,
        page: &str,
        viewer: &str,
        network: PageNetwork,
        expires: f64,
    ) -> String {
        let expires = format!("{:.0}", (expires * 1000.0).floor());
        let mark = self.keyed_text(&["view", page, viewer, network.as_str(), &expires]);
        format!("{expires}.{}.{mark}", network.as_str())
    }

    /// The network of the view token `token` when it is `viewer`'s for `page` and has not
    /// expired; why not, otherwise.
    pub(crate) fn viewed(
        &self,
        token: &str,
        page: &str,
        viewer: &str,
    ) -> Result<PageNetwork, &'static str> {
        let mut parts = token.splitn(3, '.');
        let (Some(expires), Some(network), Some(mark)) = (parts.next(), parts.next(), parts.next())
        else {
            return Err("a view token that is none");
        };
        let network = match network {
            "open" => PageNetwork::Open,
            "own" => PageNetwork::Own,
            "none" => PageNetwork::None,
            _ => return Err("a view token that is none"),
        };
        let expected = self.keyed_text(&["view", page, viewer, network.as_str(), expires]);
        if !crate::constant_time_eq(expected.as_bytes(), mark.as_bytes()) {
            return Err("a view token that is not this viewer's for this page");
        }
        match expires.parse::<f64>() {
            Ok(end) if end / 1000.0 > now() => Ok(network),
            _ => Err("a view token that has expired; reload the page"),
        }
    }

    /// Makes a single-use token for `handoff`, keeping only its digest. A person past `most`
    /// unused ones loses their oldest.
    pub(crate) fn hand_off(&self, handoff: Handoff, most: usize) -> String {
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let mut inner = self.state();
        let at = now();
        inner.handoffs.retain(|_, held| held.expires > at);
        let person = handoff.person.clone();
        inner.handoffs.insert(sha256_hex(token.as_bytes()), handoff);
        loop {
            let mine = inner
                .handoffs
                .iter()
                .filter(|(_, held)| held.person == person);
            if mine.clone().count() <= most {
                break;
            }
            let Some(oldest) = mine
                .min_by(|(_, one), (_, other)| one.expires.total_cmp(&other.expires))
                .map(|(digest, _)| digest.clone())
            else {
                break;
            };
            inner.handoffs.remove(&oldest);
        }
        token
    }

    /// Spends the hand-off `token`, whatever comes of it: what it stands for, unless it was spent
    /// already or has ended.
    pub(crate) fn take_handoff(&self, token: &str) -> Option<Handoff> {
        let handoff = self
            .state()
            .handoffs
            .remove(&sha256_hex(token.as_bytes()))?;
        (handoff.expires > now()).then_some(handoff)
    }

    /// Puts back a hand-off [`PageStore::take_handoff`] spent, for a browser that has to say it
    /// means to swap the person its pages are signed in as before it is used.
    pub(crate) fn restore_handoff(&self, token: &str, handoff: Handoff) {
        self.state()
            .handoffs
            .insert(sha256_hex(token.as_bytes()), handoff);
    }

    /// Logs why a request for a page was refused, once for each [`viewing`] key and reason.
    pub(crate) fn note(&self, key: &str, reason: &str) {
        let mut state = self.state();
        if state.noted.insert((key.to_owned(), reason.to_owned())) {
            let line = match key.split_once(' ') {
                Some((page, viewer)) => format!("page {page}, viewer {viewer}: {reason}"),
                None => format!("page {key}: {reason}"),
            };
            eprintln!("universal-exports: {line}");
            #[cfg(test)]
            state.log.push(line);
        }
    }

    /// What [`note`](Self::note) logged.
    #[cfg(test)]
    pub(crate) fn logged(&self) -> Vec<String> {
        self.state().log.clone()
    }

    /// Whether this call is the one that starts the sweeper.
    pub(crate) fn start_sweeper(&self) -> bool {
        !self
            .sweeping
            .swap(true, std::sync::atomic::Ordering::AcqRel)
    }

    fn state(&self) -> MutexGuard<'_, Inner> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A fresh page ID.
    pub(crate) fn new_id() -> String {
        format!("page-{}", uuid::Uuid::new_v4().simple())
    }

    pub(crate) fn get(&self, id: &str) -> Option<Page> {
        self.state().pages.get(id).cloned()
    }

    /// Pages of other people than `person` that are shared with someone, newest first: the
    /// ones that might be shared with `person`.
    pub(crate) fn shared_by_others(&self, person: &str) -> Vec<Page> {
        let mut pages: Vec<Page> = self
            .state()
            .pages
            .values()
            .filter(|page| page.person_id != person && !page.shares.is_empty())
            .cloned()
            .collect();
        pages.sort_by(|a, b| b.created_at.total_cmp(&a.created_at));
        pages
    }

    /// Sets whom a page is shared with.
    ///
    /// # Errors
    ///
    /// The record could not be written; nothing changed.
    pub(crate) fn share(&self, id: &str, shares: Vec<String>) -> io::Result<Option<Page>> {
        let mut state = self.state();
        let Some(page) = state.pages.get(id) else {
            return Ok(None);
        };
        let mut changed = page.clone();
        changed.shares = shares;
        self.save(&changed)?;
        state.pages.insert(changed.id.clone(), changed.clone());
        Ok(Some(changed))
    }

    /// Records that `viewer` let page `id` read their data through its feeds.
    ///
    /// # Errors
    ///
    /// The record could not be written; nothing changed.
    pub(crate) fn confirm_feeds(&self, id: &str, viewer: &str) -> io::Result<Option<Page>> {
        let mut state = self.state();
        let Some(page) = state.pages.get(id) else {
            return Ok(None);
        };
        let mut changed = page.clone();
        if !changed.feed_readers.iter().any(|reader| reader == viewer) {
            changed.feed_readers.push(viewer.to_owned());
        }
        self.save(&changed)?;
        state.pages.insert(changed.id.clone(), changed.clone());
        Ok(Some(changed))
    }

    /// Records that `viewer` no longer lets page `id` read their data through its feeds.
    ///
    /// # Errors
    ///
    /// The record could not be written; nothing changed.
    pub(crate) fn withdraw_feeds(&self, id: &str, viewer: &str) -> io::Result<Option<Page>> {
        let mut state = self.state();
        let Some(page) = state.pages.get(id) else {
            return Ok(None);
        };
        let mut changed = page.clone();
        changed.feed_readers.retain(|reader| reader != viewer);
        self.save(&changed)?;
        state.pages.insert(changed.id.clone(), changed.clone());
        Ok(Some(changed))
    }

    /// `person`'s pages, newest first.
    pub(crate) fn of(&self, person: &str) -> Vec<Page> {
        let mut pages: Vec<Page> = self
            .state()
            .pages
            .values()
            .filter(|page| page.person_id == person)
            .cloned()
            .collect();
        pages.sort_by(|a, b| b.created_at.total_cmp(&a.created_at));
        pages
    }

    /// Checks `page` and its `files` against `limits` and writes them aside. `replace` is the
    /// ID of the page these files take the place of, whose size does not count.
    ///
    /// # Errors
    ///
    /// The quota or path that refuses it, in words for her.
    pub(crate) fn prepare(
        &self,
        page: Page,
        files: &BTreeMap<String, Vec<u8>>,
        limits: &AssistantPageLimits,
    ) -> Result<Prepared, String> {
        let total: u64 = files.values().map(|bytes| bytes.len() as u64).sum();
        if files.is_empty() {
            return Err("the page has no file".to_owned());
        }
        if !limits.max_page_files.allows(files.len()) {
            return Err(format!("a page may hold {} files", limits.max_page_files));
        }
        for (path, bytes) in files {
            if !valid_path(path) {
                return Err(format!("{path:?} is not a path inside a page"));
            }
            if !limits.max_file_bytes.allows(bytes.len()) {
                return Err(format!(
                    "{path} is longer than {} bytes, the most one file of a page may hold",
                    limits.max_file_bytes
                ));
            }
        }
        if let Some(path) = files.keys().find(|path| path.starts_with(FEEDS_DIR)) {
            return Err(format!(
                "{path} is under a top-level {FEEDS_DIR} directory, where a dashboard reads its \
                 feeds as {FEEDS_DIR}NAME; put it in another directory"
            ));
        }
        if !limits.max_page_bytes.allows(total as usize) {
            return Err(format!(
                "the page is longer than {} bytes",
                limits.max_page_bytes
            ));
        }
        {
            let state = self.state();
            let others = state.pages.values().filter(|other| other.id != page.id);
            let (mut count, mut person, mut all) = (0usize, 0u64, 0u64);
            for other in others {
                all += other.bytes;
                if other.person_id == page.person_id {
                    count += 1;
                    person += other.bytes;
                }
            }
            if !limits.max_pages.allows(count + 1) {
                return Err(format!(
                    "you already have {} pages, the most kept; delete one first",
                    limits.max_pages
                ));
            }
            if !limits.max_person_bytes.allows((person + total) as usize) {
                return Err(format!(
                    "your pages would be longer than {} bytes in all",
                    limits.max_person_bytes
                ));
            }
            if !limits.max_total_bytes.allows((all + total) as usize) {
                return Err("this gateway holds all the page bytes it is set to".to_owned());
            }
        }
        let temp = self
            .dir
            .join(format!("{}.tmp-{}", page.id, uuid::Uuid::new_v4().simple()));
        let write = || -> io::Result<()> {
            for (path, bytes) in files {
                let at = inside(&temp.join("files"), path)
                    .ok_or_else(|| io::Error::other(format!("{path} is not inside the page")))?;
                if let Some(parent) = at.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(at, bytes)?;
            }
            std::fs::write(
                temp.join("meta.json"),
                serde_json::to_vec_pretty(&page).map_err(io::Error::other)?,
            )
        };
        if let Err(error) = write() {
            let _ = std::fs::remove_dir_all(&temp);
            return Err(format!("the page could not be stored: {error}"));
        }
        Ok(Prepared { page, temp })
    }

    /// Puts a prepared page in the store, in place of the one with its ID.
    ///
    /// # Errors
    ///
    /// The directory could not be moved into place.
    pub(crate) fn commit(&self, prepared: Prepared) -> io::Result<Page> {
        let Prepared { page, temp } = prepared;
        let at = self.dir.join(&page.id);
        let mut state = self.state();
        if at.exists() {
            std::fs::remove_dir_all(&at)?;
        }
        std::fs::rename(&temp, &at)?;
        if let Some(draft) = state.drafts.remove(&page.id) {
            let _ = std::fs::remove_dir_all(draft.temp);
        }
        state.pages.insert(page.id.clone(), page.clone());
        Ok(page)
    }

    /// Throws a prepared page away.
    pub(crate) fn discard(&self, prepared: Prepared) {
        let _ = std::fs::remove_dir_all(prepared.temp);
    }

    /// Keeps a replacement of a shared or public page aside until its person confirms it; an
    /// earlier one waiting for the same page is thrown away.
    pub(crate) fn hold_draft(&self, prepared: Prepared) {
        let earlier = self
            .state()
            .drafts
            .insert(prepared.page.id.clone(), prepared);
        if let Some(earlier) = earlier {
            self.discard(earlier);
        }
    }

    /// Throws away every waiting replacement `keep` does not name by its page ID and digest.
    pub(crate) fn retain_drafts(&self, keep: impl Fn(&str, &str) -> bool) {
        let mut state = self.state();
        let gone: Vec<String> = state
            .drafts
            .iter()
            .filter(|(id, draft)| !keep(id, &draft.digest()))
            .map(|(id, _)| id.clone())
            .collect();
        for id in gone {
            if let Some(draft) = state.drafts.remove(&id) {
                let _ = std::fs::remove_dir_all(draft.temp);
            }
        }
    }

    /// The replacement of page `id` waiting for its person, for the preview only they open.
    pub(crate) fn draft(&self, id: &str) -> Option<Page> {
        self.state().drafts.get(id).map(|draft| draft.page.clone())
    }

    /// One listed file of the replacement of page `id` waiting for its person.
    pub(crate) fn read_draft_file(&self, id: &str, path: &str) -> Option<Vec<u8>> {
        let state = self.state();
        let draft = state.drafts.get(id)?;
        if !draft.page.files.iter().any(|file| file.path == path) {
            return None;
        }
        let at = inside(&draft.temp.join("files"), path)?;
        drop(state);
        std::fs::read(at).ok()
    }

    /// The replacement of page `id` (or the new page of that id) waiting for its person when it
    /// is the one `digest` names, made over what the page is shared with now.
    pub(crate) fn take_draft(&self, id: &str, digest: &str) -> Option<Prepared> {
        let mut state = self.state();
        let current = state.pages.get(id).cloned();
        if state.drafts.get(id)?.digest() != digest {
            return None;
        }
        let mut draft = state.drafts.remove(id)?;
        drop(state);
        if let Some(current) = current
            && draft.rebase(&current).is_err()
        {
            self.discard(draft);
            return None;
        }
        Some(draft)
    }

    /// Rewrites a page's record.
    fn save(&self, page: &Page) -> io::Result<()> {
        std::fs::write(
            self.dir.join(&page.id).join("meta.json"),
            serde_json::to_vec_pretty(page).map_err(io::Error::other)?,
        )
    }

    /// Removes a page, with what was counted and noted of its viewing.
    pub(crate) fn delete(&self, id: &str) -> Option<Page> {
        let mut state = self.state();
        let page = state.pages.remove(id)?;
        if let Some(draft) = state.drafts.remove(id) {
            let _ = std::fs::remove_dir_all(draft.temp);
        }
        Self::forget_viewing(&mut state);
        let _ = std::fs::remove_dir_all(self.dir.join(id));
        Some(page)
    }

    /// Drops the read counts and notes of pages that are gone.
    fn forget_viewing(state: &mut Inner) {
        let Inner {
            pages,
            reads,
            noted,
            ..
        } = state;
        let standing = |key: &str| pages.contains_key(key.split(' ').next().unwrap_or(key));
        reads.retain(|key, _| standing(key));
        noted.retain(|(key, _)| standing(key));
    }

    /// Sets or clears a page's expiry: remembered pages have none.
    pub(crate) fn remember(&self, id: &str, remember: bool, ttl: Duration) -> Option<Page> {
        let mut state = self.state();
        let page = state.pages.get_mut(id)?;
        page.expires_at = if remember {
            None
        } else {
            Some(now() + ttl.as_secs_f64())
        };
        let page = page.clone();
        let _ = self.save(&page);
        Some(page)
    }

    /// The bytes of one listed file of a page.
    pub(crate) fn read_file(&self, page: &Page, path: &str) -> Option<Vec<u8>> {
        if !page.files.iter().any(|file| file.path == path) {
            return None;
        }
        let at = inside(&self.dir.join(&page.id).join("files"), path)?;
        std::fs::read(at).ok()
    }

    /// Deletes expired pages and stale uploads; answers the pages deleted.
    pub(crate) fn sweep(&self, at: f64, stage_ttl: Duration) -> Vec<Page> {
        let mut state = self.state();
        let expired: Vec<String> = state
            .pages
            .values()
            .filter(|page| page.expires_at.is_some_and(|end| end <= at))
            .map(|page| page.id.clone())
            .collect();
        let mut gone = Vec::new();
        for id in expired {
            if let Some(page) = state.pages.remove(&id) {
                if let Some(draft) = state.drafts.remove(&id) {
                    let _ = std::fs::remove_dir_all(draft.temp);
                }
                let _ = std::fs::remove_dir_all(self.dir.join(&id));
                gone.push(page);
            }
        }
        Self::forget_viewing(&mut state);
        state
            .staged
            .retain(|_, staged| staged.at.elapsed() < stage_ttl);
        gone
    }

    /// Counts a feed read of the [`viewing`] key `key`; false past `most` in the minute.
    pub(crate) fn note_read(&self, key: &str, most: usize) -> bool {
        let mut state = self.state();
        let entry = state
            .reads
            .entry(key.to_owned())
            .or_insert((Instant::now(), 0));
        if entry.0.elapsed() >= Duration::from_secs(60) {
            *entry = (Instant::now(), 0);
        }
        entry.1 += 1;
        usize::try_from(entry.1).is_ok_and(|count| ai6::Limit::at(most as u64).allows(count))
    }

    // ---- public links

    /// Gives page `id` a public link, keeping the one it has; `None` turns it off. Answers the
    /// page as it now stands.
    ///
    /// # Errors
    ///
    /// The record could not be written; nothing changed.
    pub(crate) fn set_public(&self, id: &str, on: bool) -> io::Result<Option<Page>> {
        let mut state = self.state();
        let Some(page) = state.pages.get(id) else {
            return Ok(None);
        };
        let mut changed = page.clone();
        changed.public = match (on, changed.public.take()) {
            (true, Some(kept)) => Some(kept),
            (true, None) => Some(random_token()),
            (false, _) => None,
        };
        self.save(&changed)?;
        state.pages.insert(changed.id.clone(), changed.clone());
        Ok(Some(changed))
    }

    /// The page whose public link is `token`, while it stands.
    pub(crate) fn public(&self, token: &str) -> Option<Page> {
        let at = now();
        self.state()
            .pages
            .values()
            .find(|page| {
                page.public.as_deref() == Some(token)
                    && !page.expires_at.is_some_and(|end| end <= at)
            })
            .cloned()
    }

    // ---- uploads from Stations

    /// Takes one file of a page a Station uploads for the call `digest` of `conversation`.
    ///
    /// # Errors
    ///
    /// The reason it was refused.
    pub(crate) fn stage_file(
        &self,
        station: &str,
        conversation: &str,
        digest: &str,
        path: &str,
        bytes: Vec<u8>,
        limits: &AssistantPageLimits,
    ) -> Result<(), String> {
        if !valid_path(path) {
            return Err(format!("{path:?} is not a path inside a page"));
        }
        if !limits.max_file_bytes.allows(bytes.len()) {
            return Err(format!(
                "{path} is longer than {} bytes",
                limits.max_file_bytes
            ));
        }
        let key = (conversation.to_owned(), digest.to_owned());
        let mut state = self.state();
        if !state.staged.contains_key(&key) && !limits.staged_uploads.allows(state.staged.len() + 1)
        {
            return Err("too many uploads wait to be published".to_owned());
        }
        let staged = state.staged.entry(key).or_insert_with(|| Staged {
            station: station.to_owned(),
            files: BTreeMap::new(),
            bytes: 0,
            at: Instant::now(),
            done: None,
        });
        if staged.station != station || staged.done.is_some() {
            return Err("this upload is not open to that Station".to_owned());
        }
        let before = staged.files.get(path).map_or(0, Vec::len) as u64;
        let bytes_total = staged.bytes - before + bytes.len() as u64;
        if !limits
            .max_page_files
            .allows(staged.files.len() + usize::from(before == 0))
        {
            return Err(format!("a page may hold {} files", limits.max_page_files));
        }
        if !limits.max_page_bytes.allows(bytes_total as usize) {
            return Err(format!("a page may hold {} bytes", limits.max_page_bytes));
        }
        staged.bytes = bytes_total;
        staged.files.insert(path.to_owned(), bytes);
        Ok(())
    }

    /// Ends an upload with the Station's manifest, or its refusal.
    ///
    /// # Errors
    ///
    /// No such upload for that Station.
    pub(crate) fn stage_done(
        &self,
        station: &str,
        conversation: &str,
        digest: &str,
        outcome: Result<Vec<AssistantPageFile>, String>,
        limits: &AssistantPageLimits,
    ) -> Result<(), String> {
        let key = (conversation.to_owned(), digest.to_owned());
        {
            let mut state = self.state();
            if !state.staged.contains_key(&key)
                && !limits.staged_uploads.allows(state.staged.len() + 1)
            {
                return Err("too many uploads wait to be published".to_owned());
            }
            let staged = state.staged.entry(key).or_insert_with(|| Staged {
                station: station.to_owned(),
                files: BTreeMap::new(),
                bytes: 0,
                at: Instant::now(),
                done: None,
            });
            if staged.station != station {
                return Err("this upload is not open to that Station".to_owned());
            }
            staged.done = Some(outcome);
        }
        self.staged.notify_waiters();
        Ok(())
    }

    /// Takes the upload for the call, waiting up to `wait` for the Station to finish it; its
    /// files are checked against the manifest. A refusal, a mismatch or silence is the error.
    pub(crate) async fn claim(
        &self,
        conversation: &str,
        digest: &str,
        wait: Duration,
    ) -> Result<BTreeMap<String, Vec<u8>>, String> {
        let key = (conversation.to_owned(), digest.to_owned());
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let notified = self.staged.notified();
            tokio::pin!(notified);
            // Registered before the look, so a `done` between the look and the wait is seen.
            notified.as_mut().enable();
            {
                let mut state = self.state();
                if state
                    .staged
                    .get(&key)
                    .is_some_and(|staged| staged.done.is_some())
                    && let Some(staged) = state.staged.remove(&key)
                {
                    return match staged.done {
                        Some(Ok(manifest)) => verify(staged.files, manifest),
                        Some(Err(reason)) => Err(format!("the Station refused it: {reason}")),
                        None => Err("the upload did not finish".to_owned()),
                    };
                }
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                self.state().staged.remove(&key);
                return Err(format!(
                    "the Station sent no files within {} seconds; is the path under \
                     personal/ or scratch/?",
                    wait.as_secs()
                ));
            }
        }
    }
}

/// The files a Station sent, held to the manifest it ended with: each listed file arrived with
/// its size and SHA-256, and nothing else did.
fn verify(
    files: BTreeMap<String, Vec<u8>>,
    manifest: Vec<AssistantPageFile>,
) -> Result<BTreeMap<String, Vec<u8>>, String> {
    if manifest.len() != files.len() {
        return Err("the Station's manifest does not match what it sent".to_owned());
    }
    for file in &manifest {
        match files.get(&file.path) {
            Some(bytes) if bytes.len() as u64 == file.bytes && sha256_hex(bytes) == file.sha256 => {
            }
            _ => {
                return Err(format!(
                    "{} does not match the Station's manifest",
                    file.path
                ));
            }
        }
    }
    Ok(files)
}

// ---------------------------------------------------------------------------------------
// Headers
// ---------------------------------------------------------------------------------------

/// The origin of the pages' base: `frame-ancestors` is compared with a parent's origin, whose path
/// is `/`, so a source with any other path never matches and the browser blocks the frame.
fn origin_of(base: &str) -> &str {
    let after_scheme = base.find("://").map_or(0, |at| at + 3);
    base[after_scheme..]
        .find('/')
        .map_or(base, |at| &base[..after_scheme + at])
}

/// The `sandbox` tokens of a page for `network` and `scripts`, never `allow-same-origin` or
/// `allow-top-navigation*`, so a page is an opaque origin and cannot reach its host. Only `open`
/// lets a page open windows: a window the sandbox does not hold is a way out for what the page
/// read.
fn sandbox_tokens(network: PageNetwork, scripts: bool) -> String {
    let mut tokens = String::from("allow-forms");
    if network == PageNetwork::Open {
        tokens.push_str(" allow-popups allow-popups-to-escape-sandbox");
    }
    tokens.push_str(" allow-downloads allow-modals");
    if scripts {
        tokens.push_str(" allow-scripts");
    }
    tokens
}

/// The CSP of every page response for `network` and `scripts`; `base` is the pages' base, whose
/// origin alone may frame a page. `own` and `none` load only the page's own files, post no form
/// outside, and open no window; `own` may also fetch its own files and feeds, `none` fetches
/// nothing. What a CSP cannot block is in the docs: WebRTC, and a page navigating its own frame.
pub(crate) fn page_csp(base: &str, network: PageNetwork, scripts: bool) -> String {
    let mut csp = format!("sandbox {}", sandbox_tokens(network, scripts));
    let _ = write!(csp, "; frame-ancestors {}", origin_of(base));
    let default_src = "default-src 'self' data: blob: 'unsafe-inline' 'unsafe-eval'";
    match network {
        PageNetwork::Own => {
            let _ = write!(
                csp,
                "; {default_src}; connect-src 'self' data: blob:; form-action 'self'"
            );
        }
        PageNetwork::None => {
            let _ = write!(
                csp,
                "; {default_src}; connect-src 'none'; form-action 'self'"
            );
        }
        _ => {}
    }
    csp
}

/// The CSP of the gateway's frame document: no script, only what is under the pages' base
/// framed (`frame-src` takes a path as a prefix only with a trailing slash).
pub(crate) fn frame_csp(base: &str) -> String {
    format!(
        "default-src 'none'; style-src 'unsafe-inline'; img-src data:; frame-src {base}/; \
         form-action 'self'; base-uri 'none'; frame-ancestors 'none'"
    )
}

/// `GET /p/{id}/draft/`: the replacement of a shared or public page that waits for its person's
/// Confirm, framed for that person alone and with no network, so they see what they confirm.
/// Nobody else, the page's viewers and public link included, can open it.
async fn draft_frame(
    State(gateway): State<Gateway>,
    UrlPath(id): UrlPath<String>,
    connection: Option<Extension<ConnectInfo<SocketAddr>>>,
    certificates: Option<Extension<ClientCertificates>>,
    headers: HeaderMap,
) -> Response {
    if !matches!(loads(&headers), Loads::Page) {
        return gone();
    }
    let (store, page, viewer, limits) =
        match asked(&gateway, &id, &headers, (connection, certificates)).await {
            Ok(asked) => asked,
            Err(refused) => return *refused,
        };
    let Some(mut draft) = store
        .draft(&page.id)
        .filter(|_| viewer.id == page.person_id)
    else {
        return gone();
    };
    draft.title = format!("Preview: {}", draft.title);
    // Its files sit under a view token of their own, as a published page's do, so a request that
    // only carries the cookie reads nothing of it.
    let expires = now() + limits.open_ttl.0.as_secs_f64();
    let token = store.view_token(&draft_key(&page.id), &viewer.id, PageNetwork::None, expires);
    let src = format!("{token}/f/");
    let mut response = frame_html(
        &draft,
        &Viewing::Person(&viewer.id),
        "",
        &src,
        (&limits, PageNetwork::None),
        None,
    )
    .into_response();
    *response.headers_mut() = frame_headers(&pages_base(&gateway));
    response
}

/// What a preview's view token is made for: a page's own tokens never open its draft.
fn draft_key(id: &str) -> String {
    format!("{id}#draft")
}

/// `GET /p/{id}/draft/{token}/f/{path}`: a file of the preview, for the page's person alone, with
/// no network, under the view token its frame named.
async fn draft_file(
    State(gateway): State<Gateway>,
    UrlPath((id, token, path)): UrlPath<(String, String, String)>,
    Query(query): Query<FileQuery>,
    connection: Option<Extension<ConnectInfo<SocketAddr>>>,
    certificates: Option<Extension<ClientCertificates>>,
    headers: HeaderMap,
) -> Response {
    let (store, page, viewer, limits) =
        match asked(&gateway, &id, &headers, (connection, certificates)).await {
            Ok(asked) => asked,
            Err(refused) => return *refused,
        };
    if viewer.id != page.person_id
        || store
            .viewed(&token, &draft_key(&page.id), &viewer.id)
            .is_err()
    {
        return gone();
    }
    let Some(draft) = store.draft(&page.id) else {
        return gone();
    };
    let csp = page_csp(&pages_base(&gateway), PageNetwork::None, limits.scripts);
    store
        .read_draft_file(&page.id, &path)
        .and_then(|bytes| serve_bytes(&draft, &path, bytes, query.source.is_some(), &csp))
        .unwrap_or_else(gone)
}

/// The headers every page response carries, the CSP in `csp`.
fn page_headers(csp: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    let set = |headers: &mut HeaderMap, name: HeaderName, value: &str| {
        if let Ok(value) = HeaderValue::from_str(value) {
            headers.insert(name, value);
        }
    };
    set(&mut headers, CONTENT_SECURITY_POLICY, csp);
    set(&mut headers, X_CONTENT_TYPE_OPTIONS, "nosniff");
    set(&mut headers, REFERRER_POLICY, "no-referrer");
    set(&mut headers, CACHE_CONTROL, "no-store, private");
    // The opaque page loads its own files from another origin as it sees it: who asks, and the
    // view token its frame named, guard them.
    set(
        &mut headers,
        HeaderName::from_static("cross-origin-resource-policy"),
        "cross-origin",
    );
    set(
        &mut headers,
        HeaderName::from_static("access-control-allow-origin"),
        "*",
    );
    headers
}

/// The profile a link is served under: the administrator's, or tighter when the viewer asked.
pub(crate) fn profile(limits: &AssistantPageLimits, asked: Option<PageNetwork>) -> PageNetwork {
    limits.network.tighter(asked.unwrap_or(PageNetwork::Open))
}

// ---------------------------------------------------------------------------------------
// Serving
// ---------------------------------------------------------------------------------------

/// Where pages are served from: a directory, and optionally their own origin and listener.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PagesConfig {
    /// Where pages are kept.
    pub dir: PathBuf,
    /// `[pages] origin`: the pages' own origin, such as `https://pages.example.net`. Without
    /// one, pages are served under `/pages/` on the API's origin, by design.
    pub origin: Option<String>,
    /// `[pages] listen`: the loopback address of the pages' own listener (with `origin`).
    pub listen: Option<std::net::SocketAddr>,
}

impl PagesConfig {
    /// Pages kept in `dir`, served on the API's own origin.
    #[must_use]
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            origin: None,
            listen: None,
        }
    }

    /// Serves pages on their own `origin` and `listen` address.
    #[must_use]
    pub fn with_origin(mut self, origin: impl Into<String>, listen: std::net::SocketAddr) -> Self {
        self.origin = Some(origin.into());
        self.listen = Some(listen);
        self
    }
}

/// The base URL pages are served under, no trailing slash.
pub(crate) fn pages_base(gateway: &Gateway) -> String {
    match gateway
        .pages_config
        .as_ref()
        .and_then(|config| config.origin.clone())
    {
        Some(origin) => origin.trim_end_matches('/').to_owned(),
        None => format!("{}/pages", gateway.public_origin().trim_end_matches('/')),
    }
}

/// The routes of pages. `/p/{id}/` is a private page's frame; `/p/{id}/{token}/f/{path}` and
/// `/p/{id}/{token}/data/{name}` are its files and feeds under the view token the frame names,
/// each feed also at `/p/{id}/{token}/f/data/{name}`, where `data/NAME` from a file at the top of
/// the page leads. Every one of them names its viewer ([`page_access::viewer`]) and checks
/// [`may_view`]. `/s/{token}/` and `/s/{token}/f/{path}` are a public link's frame and files, with
/// no feed. Nothing of `/v1`.
pub(crate) fn pages_router() -> Router<Gateway> {
    Router::new()
        .route("/p/{id}/", get(frame).post(continue_as))
        .route("/p/{id}/draft/", get(draft_frame))
        .route("/p/{id}/draft/{token}/f/{*path}", get(draft_file))
        .route("/p/{id}/{token}/f/{*path}", get(file))
        .route("/p/{id}/{token}/data/{name}", get(feed))
        .route("/p/{id}/{token}/confirm", post(confirm))
        .route("/p/{id}/{token}/withdraw", post(withdraw))
        .route("/p/{id}/{token}/f/data/{name}", get(feed))
        .route("/s/{token}/", get(public_frame))
        .route("/s/{token}/f/{*path}", get(public_file))
}

fn gone() -> Response {
    StatusCode::NOT_FOUND.into_response()
}

/// What the compartments grant now, read for one decision; `None` without a configuration
/// provider or when it cannot be read, which grants nothing.
async fn compartments_now(gateway: &Gateway) -> Option<ai6::CompiledCompartments> {
    let roster = gateway.roster.clone()?;
    tokio::task::spawn_blocking(move || {
        ai6::directorates::m::compartments::current(roster.as_ref()).ok()
    })
    .await
    .ok()?
}

/// Whether `person` holds `mission.read` on Operation `operation`, compartments and the tree of
/// Operations included.
pub(crate) async fn reads_operation(gateway: &Gateway, person: &Person, operation: &str) -> bool {
    crate::resource_action_allowed(
        gateway,
        person.clone(),
        crate::tree::operation_resource(operation),
        "mission.read",
    )
    .await
    .unwrap_or(false)
}

/// Whether `person` is read into compartment `id` now.
pub(crate) async fn read_into(gateway: &Gateway, person: &Person, id: &str) -> bool {
    compartments_now(gateway)
        .await
        .is_some_and(|compiled| compiled.person_holds(id, person))
}

/// Whether `viewer` may read `page`: its person, or someone one of its shares names while
/// `limits` lets pages be shared. An administrator is no exception.
pub(crate) async fn may_view(
    gateway: &Gateway,
    page: &Page,
    viewer: &Person,
    limits: &AssistantPageLimits,
) -> bool {
    if page.person_id == viewer.id {
        return true;
    }
    if !limits.sharing {
        return false;
    }
    for share in &page.shares {
        let named = match share_subject(share) {
            Some(("compartment", id)) => read_into(gateway, viewer, id).await,
            Some(("operation", id)) => reads_operation(gateway, viewer, id).await,
            Some(_) => share
                .parse::<ai6::Subject>()
                .is_ok_and(|subject| subject.matches(viewer)),
            None => false,
        };
        if named {
            return true;
        }
    }
    false
}

/// The live `[assistant.pages]`; `None` when the roster cannot be read.
async fn page_limits(gateway: &Gateway) -> Option<AssistantPageLimits> {
    Some(
        super::assistant_settings(gateway)
            .await
            .ok()?
            .pages()
            .clone(),
    )
}

/// What a viewer whose sign-in has ended reads.
pub(crate) const SIGNED_OUT: &str = "You are signed out: your sign-in has ended. Sign in to \
                                     Outer Office and open the page again.";

/// `403` with [`SIGNED_OUT`], as plain text nothing runs in.
fn signed_out() -> Response {
    let mut headers = page_headers("sandbox; default-src 'none'");
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    (StatusCode::FORBIDDEN, headers, SIGNED_OUT).into_response()
}

/// A request for private page `id`, once it names a person who may read the page now: the page,
/// the person and the live `[assistant.pages]`; otherwise the answer to give, its reason logged.
/// A request that names nobody, or someone the page is hidden from, is answered as a page that
/// does not exist.
async fn asked(
    gateway: &Gateway,
    id: &str,
    headers: &HeaderMap,
    connection: Connection,
) -> Result<(std::sync::Arc<PageStore>, Page, Person, AssistantPageLimits), Box<Response>> {
    let refused = || Box::new(gone());
    let store = gateway.pages.clone().ok_or_else(refused)?;
    let at = now();
    let page = store
        .get(id)
        .filter(|page| !page.expires_at.is_some_and(|end| end <= at))
        .ok_or_else(refused)?;
    let viewer = match page_access::viewer(gateway, headers, connection).await {
        Ok(viewer) => viewer,
        Err(NoViewer::SignedOut) => {
            store.note(
                &page.id,
                "asked for with the cookie of a sign-in that has ended",
            );
            return Err(Box::new(signed_out()));
        }
        Err(NoViewer::Nobody) => return Err(refused()),
        Err(NoViewer::Unavailable) => {
            store.note(&page.id, "the viewer could not be told");
            return Err(Box::new(StatusCode::SERVICE_UNAVAILABLE.into_response()));
        }
    };
    let Some(limits) = page_limits(gateway).await else {
        store.note(&page.id, "the roster could not be read");
        return Err(Box::new(StatusCode::SERVICE_UNAVAILABLE.into_response()));
    };
    if !may_view(gateway, &page, &viewer, &limits).await {
        store.note(
            &viewing(&page.id, &viewer.id),
            "the viewer may not read the page",
        );
        return Err(refused());
    }
    if page.kind == Kind::Live {
        return Err(Box::new(in_the_app()));
    }
    Ok((store, page, viewer, limits))
}

/// What a browser is told of a live report: it is drawn by the app from the gateway's own
/// routes, so nothing of it is served here, no script and no file.
fn in_the_app() -> Response {
    let mut headers = page_headers("sandbox; default-src 'none'");
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    (
        StatusCode::NOT_FOUND,
        headers,
        "This is a live report: open it in Outer Office.",
    )
        .into_response()
}

/// A `303 See Other` to `to`.
fn see_other(to: &str) -> Response {
    let mut response = StatusCode::SEE_OTHER.into_response();
    if let Ok(to) = HeaderValue::from_str(to) {
        response.headers_mut().insert(LOCATION, to);
    }
    response
}

/// Whether a request is a top-level navigation: the frame's own load is an `iframe` and a
/// page's loads are other destinations.
fn top_level(headers: &HeaderMap) -> bool {
    headers
        .get("sec-fetch-dest")
        .and_then(|value| value.to_str().ok())
        == Some("document")
}

/// What a request for a frame is.
enum Loads {
    /// A browser loading the page: a navigation, or a frame of the pages' own address.
    Page,
    /// A request that says nothing of what it loads (a script's `fetch` is `empty`, but a client
    /// that sends no `Sec-Fetch-Dest` could be anything): it opens nothing and records nothing.
    Unknown,
    /// Another site's `<img>`, `<script>`, `fetch` or `<iframe>`.
    Elsewhere,
}

/// Classifies a request for a frame by `Sec-Fetch-Dest`: `document` is a browser navigating, and
/// `iframe` only counts when the site that framed it is this origin, since another site's frame
/// would otherwise write an "opened" audit record and mint a view token for whoever it reaches.
fn loads(headers: &HeaderMap) -> Loads {
    let site = headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok());
    match headers
        .get("sec-fetch-dest")
        .and_then(|value| value.to_str().ok())
    {
        // A browser too old to send fetch metadata sends neither header; one that sends the
        // site and no destination is not one.
        None if site.is_none() => Loads::Unknown,
        None => Loads::Elsewhere,
        Some("document") => Loads::Page,
        Some("iframe") if site == Some("same-origin") => Loads::Page,
        Some(_) => Loads::Elsewhere,
    }
}

/// Whether a post to the pages' own address came from it: by the fetch metadata when the browser
/// sends it, else by `Origin`, which every browser sends with a post and which another site's
/// form carries as its own.
fn same_origin_post(gateway: &Gateway, headers: &HeaderMap) -> bool {
    match headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok())
    {
        Some(site) => site == "same-origin",
        None => {
            !headers.contains_key("sec-fetch-dest")
                && headers.get(ORIGIN).is_some_and(|origin| {
                    origin.as_bytes() == origin_of(&pages_base(gateway)).as_bytes()
                })
        }
    }
}

/// What a request that names no destination is given: a page with a link, which a browser opens
/// as a navigation. It looks nothing up, so it says nothing of whether the page exists.
fn open_link(gateway: &Gateway, id: &str, network: Option<&str>) -> Response {
    let base = pages_base(gateway);
    // A form post of the pages' own address: a browser that sends no fetch metadata cannot be
    // told a link click from another site's, but it does send `Origin` with a post.
    let network = network
        .map(|network| {
            format!(
                "<input type=\"hidden\" name=\"network\" value=\"{}\">",
                escape(network)
            )
        })
        .unwrap_or_default();
    let html = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>Open this page</title>\
</head><body><form method=\"post\" action=\"{base}/p/{id}/\">{network}\
<button type=\"submit\">Open this page</button></form></body></html>",
        id = percent(id),
    );
    let mut response = (StatusCode::OK, html).into_response();
    *response.headers_mut() = frame_headers(&base);
    response
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct FrameQuery {
    /// `none`, `own` or `open`: a tighter network than the deployment's, for this opening.
    network: Option<String>,
    /// A hand-off's single-use token, which [`handed_off`] spends.
    handoff: Option<String>,
}

/// `GET /p/{id}/?handoff=`: a browser the app sent here with a hand-off and perhaps no cookie.
/// Spends the token, then sets the page cookie and sends the browser to the page's clean address,
/// so the token leaves the address bar. Anything but a good token for this page answers as a page
/// that does not exist. Only a navigation spends one: another site's `<img>`, a prefetch or a
/// `HEAD` would otherwise use it up, or set the cookie, without the person opening anything.
async fn handed_off(
    gateway: &Gateway,
    id: &str,
    token: &str,
    network: Option<&str>,
    method: &Method,
    headers: &HeaderMap,
    swap: bool,
) -> Response {
    let navigation = if swap {
        // The button of the prompt below: a form post of the pages' own frame document.
        *method == Method::POST && same_origin_post(gateway, headers)
    } else {
        *method == Method::GET
            && !headers.contains_key("sec-purpose")
            && headers
                .get("sec-fetch-dest")
                .is_none_or(|dest| dest == "document")
    };
    if !navigation || !matches!(network, None | Some("none" | "own" | "open")) {
        return gone();
    }
    let Some(store) = gateway.pages.clone() else {
        return gone();
    };
    let handoff = store.take_handoff(token);
    let at = now();
    let Some(page) = store
        .get(id)
        .filter(|page| !page.expires_at.is_some_and(|end| end <= at))
    else {
        return gone();
    };
    let Some(handoff) = handoff.filter(|handoff| handoff.page == page.id) else {
        store.note(&page.id, "a hand-off spent, ended or for another page");
        return gone();
    };
    if let Some(binder) = &handoff.binder {
        let held = page_access::hand_nonce(headers).map(|nonce| sha256_hex(nonce.as_bytes()));
        if held.as_deref() != Some(binder.as_str()) {
            store.note(
                &page.id,
                "a hand-off used by a browser that did not ask for it",
            );
            return gone();
        }
    }
    let Some(viewer) = handoff_viewer(gateway, &store, &page, &handoff).await else {
        return gone();
    };
    // A browser that already holds a page cookie of another signed-in person is not signed in
    // as someone else by a link: whoever made the link may be that someone else. It asks first.
    if !swap
        && let Ok(held) = page_access::viewer(gateway, headers, (None, None)).await
        && held.id != viewer.id
    {
        let held_label = crate::principals::label_of(gateway, &held.id).await;
        let for_label = crate::principals::label_of(gateway, &viewer.id).await;
        store.restore_handoff(token, handoff);
        let (held_label, for_label) = (
            format!("{held_label} (person:{})", held.id),
            format!("{for_label} (person:{})", viewer.id),
        );
        store.note(
            &viewing(&page.id, &viewer.id),
            "a hand-off for another person than the browser's pages are signed in as",
        );
        return swap_prompt(
            gateway,
            &page.id,
            (token, network),
            (&held_label, &for_label),
        );
    }
    let registry = gateway.registry.clone();
    let sign_in = handoff.sign_in.clone();
    let Some(Ok(Ok(Some(login)))) = (match registry {
        Some(registry) => {
            Some(tokio::task::spawn_blocking(move || registry.login_by_id(&sign_in)).await)
        }
        None => None,
    }) else {
        store.note(
            &viewing(&page.id, &viewer.id),
            "a hand-off whose sign-in has ended",
        );
        return gone();
    };
    let seconds = login.expires_at() - now();
    let Some(cookie) = page_access::handed_off_cookie(gateway, &handoff.sign_in, seconds) else {
        return gone();
    };
    // The audit record comes before the browser holds the cookie.
    if super::audit(
        gateway,
        &viewer,
        "moneypenny.page.handoff_used",
        String::new(),
        Some(RESOURCE.to_owned()),
        &page.id,
    )
    .await
    .is_err()
    {
        store.note(&page.id, "a hand-off that could not be audited");
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let mut clean = format!("{}/p/{}/", pages_base(gateway), percent(&page.id));
    if let Some(network) = network {
        clean.push_str(&format!("?network={network}"));
    }
    let mut response = see_other(&clean);
    let answer = response.headers_mut();
    answer.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    answer.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    page_access::append(answer, Some(cookie));
    response
}

/// The page a browser is shown when a hand-off is for someone other than the person its pages are
/// signed in as: who is signed in, who the link is for, and a button that is a form post of this
/// page's own address, with no script, that signs it in as the other.
fn swap_prompt(
    gateway: &Gateway,
    id: &str,
    (token, network): (&str, Option<&str>),
    (held, linked): (&str, &str),
) -> Response {
    let base = pages_base(gateway);
    let fields = format!(
        "<input type=\"hidden\" name=\"handoff\" value=\"{}\">{}",
        escape(token),
        network
            .map(|network| format!(
                "<input type=\"hidden\" name=\"network\" value=\"{}\">",
                escape(network)
            ))
            .unwrap_or_default()
    );
    let html = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>Open this page</title>\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><style>\
body{{font:16px system-ui,sans-serif;max-width:34rem;margin:3rem auto;padding:0 1rem}}\
</style></head><body><p>You are signed in to pages as <b>{held}</b>; this link is for \
<b>{linked}</b>. Continue as {linked}?</p>\
<form method=\"post\" action=\"{base}/p/{id}/\">{fields}<button type=\"submit\">Continue as \
{linked}</button></form></body></html>",
        held = escape(held),
        linked = escape(linked),
        id = percent(id),
    );
    let mut response = (StatusCode::OK, html).into_response();
    *response.headers_mut() = frame_headers(&base);
    response
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ContinueForm {
    handoff: String,
    network: Option<String>,
}

/// `POST /p/{id}/`: the button of [`swap_prompt`], from the pages' own address.
async fn continue_as(
    State(gateway): State<Gateway>,
    UrlPath(id): UrlPath<String>,
    connection: Option<Extension<ConnectInfo<SocketAddr>>>,
    certificates: Option<Extension<ClientCertificates>>,
    method: Method,
    headers: HeaderMap,
    axum::Form(form): axum::Form<ContinueForm>,
) -> Response {
    // The button of [`open_link`]: no hand-off, only the person's own click on the pages' own
    // address, which opens the page as a navigation would.
    if form.handoff.is_empty() {
        if method != Method::POST || !same_origin_post(&gateway, &headers) {
            return gone();
        }
        return open_frame(
            &gateway,
            &id,
            form.network.as_deref(),
            &headers,
            (connection, certificates),
        )
        .await;
    }
    handed_off(
        &gateway,
        &id,
        &form.handoff,
        form.network.as_deref(),
        &method,
        &headers,
        true,
    )
    .await
}

/// The person a hand-off stands for, when the page may still be shown to them.
async fn handoff_viewer(
    gateway: &Gateway,
    store: &PageStore,
    page: &Page,
    handoff: &Handoff,
) -> Option<Person> {
    let Ok(viewer) = crate::person_by_id(gateway, handoff.person.clone()).await else {
        store.note(&page.id, "a hand-off whose person cannot be found");
        return None;
    };
    let limits = page_limits(gateway).await?;
    if !may_view(gateway, page, &viewer, &limits).await {
        store.note(
            &viewing(&page.id, &viewer.id),
            "a hand-off to someone who may not read the page",
        );
        return None;
    }
    Some(viewer)
}

/// `GET /p/{id}/`: a private page's frame, for its person and whom it is shared with, opened from
/// the app, a bookmark, a new tab or another device alike. The page in it is named under a view
/// token for this viewer and opening ([`PageStore::view_token`]); each opening is audited.
async fn frame(
    State(gateway): State<Gateway>,
    UrlPath(id): UrlPath<String>,
    Query(query): Query<FrameQuery>,
    connection: Option<Extension<ConnectInfo<SocketAddr>>>,
    certificates: Option<Extension<ClientCertificates>>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    if let Some(token) = &query.handoff {
        let network = query.network.as_deref();
        return handed_off(&gateway, &id, token, network, &method, &headers, false).await;
    }
    // Another site's `<img>`, `<script>` or `<iframe>` for this address would otherwise write an
    // "opened" audit record and mint a view token for the person whose cookie it carries.
    match loads(&headers) {
        Loads::Page => {}
        Loads::Unknown => return open_link(&gateway, &id, query.network.as_deref()),
        Loads::Elsewhere => return gone(),
    }
    open_frame(
        &gateway,
        &id,
        query.network.as_deref(),
        &headers,
        (connection, certificates),
    )
    .await
}

/// The frame of private page `id` for the person the request names: audited, with its view token.
async fn open_frame(
    gateway: &Gateway,
    id: &str,
    network: Option<&str>,
    headers: &HeaderMap,
    connection: Connection,
) -> Response {
    let (store, page, viewer, limits) = match asked(gateway, id, headers, connection).await {
        Ok(asked) => asked,
        Err(refused) => return *refused,
    };
    let asked_network = match network {
        None => None,
        Some("none") => Some(PageNetwork::None),
        Some("own") => Some(PageNetwork::Own),
        Some("open") => Some(PageNetwork::Open),
        Some(_) => return StatusCode::BAD_REQUEST.into_response(),
    };
    let network = profile(&limits, asked_network);
    let mut expires = now() + limits.open_ttl.0.as_secs_f64();
    if let Some(end) = page.expires_at {
        expires = expires.min(end);
    }
    let token = store.view_token(&page.id, &viewer.id, network, expires);
    audit_opened(gateway, &viewer, &page, network).await;
    let base = pages_base(gateway);
    let src = format!("{token}/f/");
    let owner = if viewer.id == page.person_id {
        String::new()
    } else {
        crate::principals::label_of(gateway, &page.person_id).await
    };
    // Feeds read as whoever opens the page: another person than its own is asked once.
    let confirm = if needs_confirmation(&page, &viewer, &limits) {
        Some((token.as_str(), true))
    } else if reads_as_viewer(&page, &viewer, &limits) {
        Some((token.as_str(), false))
    } else {
        None
    };
    let mut response = frame_html(
        &page,
        &Viewing::Person(&viewer.id),
        &owner,
        &src,
        (&limits, network),
        confirm,
    )
    .into_response();
    *response.headers_mut() = frame_headers(&base);
    response
}

/// Everything the frame document and the framed page need to be served.
fn frame_headers(base: &str) -> HeaderMap {
    let mut headers = page_headers(&frame_csp(base));
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    headers.remove(HeaderName::from_static("access-control-allow-origin"));
    headers
}

/// Audits an opening of `page` by `viewer`.
async fn audit_opened(gateway: &Gateway, viewer: &Person, page: &Page, network: PageNetwork) {
    let _ = super::audit(
        gateway,
        viewer,
        "moneypenny.page.opened",
        String::new(),
        Some(RESOURCE.to_owned()),
        &format!("{} ({})", page.id, network.as_str()),
    )
    .await;
}

/// Whom a frame is shown to.
enum Viewing<'a> {
    /// A signed-in viewer, by their ID.
    Person(&'a str),
    /// Anyone holding the page's public link.
    Public,
}

/// The frame: the classification bar above an iframe of the page's entry under `src`. A
/// viewer's frame drops the bar with `[assistant.pages] frame = false`; a public one never does.
fn frame_html(
    page: &Page,
    viewing: &Viewing,
    owner: &str,
    src: &str,
    (limits, network): (&AssistantPageLimits, PageNetwork),
    confirm: Option<(&str, bool)>,
) -> String {
    let expiry = match page.expires_at {
        Some(end) => format!("Expires {}.", escape(&utc_text(end))),
        None => "Remembered.".to_owned(),
    };
    let what = format!(
        "{} <b>{}</b>.",
        escape(page.kind.as_str()),
        escape(&page.title)
    );
    let marked = if page.marks.is_empty() {
        String::new()
    } else {
        format!(
            " She made it after reading what an exposed Run wrote ({}): its text is unverified.",
            page.marks
                .iter()
                .map(|mark| escape(mark))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let (note, bar) = match viewing {
        Viewing::Person(viewer) => {
            // The owner's name (their ID when never seen), or "you" to the owner.
            let mut note = if *viewer == page.person_id {
                format!("Made by Moneypenny for you, not part of Outer Office. {what} {expiry}")
            } else {
                format!(
                    "Made by Moneypenny for {}, not part of Outer Office. {what} {expiry}",
                    escape(owner),
                )
            };
            if *viewer != page.person_id {
                let _ = write!(note, " Shared by {}.", escape(owner));
            }
            note.push_str(&marked);
            (note, limits.frame)
        }
        Viewing::Public => (
            format!(
                "Made by Moneypenny, not part of Outer Office. {what} Public: anyone with this \
                 link sees this page, without live data. {expiry}{marked}"
            ),
            true,
        ),
    };
    // The question comes whatever `frame` says, and cannot be hidden: until it is answered the
    // page's feeds stay off.
    let ask = confirm.map(|(token, asking)| {
        let reads = page
            .feeds
            .iter()
            .map(|feed| format!("{} {}", escape(&feed.tool), escape(&feed.input_json())))
            .collect::<Vec<_>>()
            .join("; ");
        if asking {
            format!(
                "<form class=\"ask\" method=\"post\" action=\"{token}/confirm\"><span>This page \
reads your data: {reads}. Its feeds stay off until you allow them.</span>\
<button type=\"submit\">Allow</button></form>"
            )
        } else {
            format!(
                "<form class=\"ask\" method=\"post\" action=\"{token}/withdraw\"><span>This page \
reads your data: {reads}.</span>\
<button type=\"submit\">Stop reading my data</button></form>"
            )
        }
    });
    let bar = if bar {
        format!(
            "<input type=\"checkbox\" id=\"c\" aria-label=\"Hide the notice\">\
<div class=\"bar\" role=\"note\"><span>{note}</span><label for=\"c\" title=\"Hide for this view\">&#10005;</label></div>"
        )
    } else {
        String::new()
    };
    let bar = format!("{bar}{}", ask.unwrap_or_default());
    let sandbox = sandbox_tokens(network, limits.scripts);
    let entry = page
        .entry
        .split('/')
        .map(percent)
        .collect::<Vec<_>>()
        .join("/");
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{title}</title>\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><style>\
html,body{{height:100%;margin:0}}body{{display:flex;flex-direction:column;font:14px system-ui,sans-serif}}\
.bar{{background:#e8eef7;color:#10233f;padding:.45rem .8rem;display:flex;gap:.8rem;align-items:flex-start;\
border-bottom:1px solid #9fb3cf}}\
.ask{{background:#fdf0d5;color:#3d2b00;padding:.45rem .8rem;display:flex;gap:.8rem;align-items:center;\
border-bottom:1px solid #d9b45a}}.ask span{{flex:1}}\
.bar span{{flex:1}}.bar label{{cursor:pointer;font-weight:700;padding:0 .4rem}}\
#c{{position:absolute;opacity:0;pointer-events:none}}#c:checked~.bar{{display:none}}\
iframe{{flex:1;border:0;width:100%;background:#fff}}</style></head><body>{bar}\
<iframe src=\"{src}{entry}\" sandbox=\"{sandbox}\" allow=\"fullscreen\" referrerpolicy=\"no-referrer\" \
title=\"{title}\"></iframe></body></html>",
        title = escape(&page.title),
    )
}

/// `part` percent-encoded for a URL path segment.
pub(crate) fn percent(part: &str) -> String {
    let mut out = String::new();
    for byte in part.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[derive(Deserialize)]
struct FileQuery {
    source: Option<String>,
}

/// A request for a file or feed of private page `id` under view token `token`: the request names
/// its viewer, who may read the page, and the token is the one the frame named for them. Answers
/// the page, the viewer, the live `[assistant.pages]` and the token's network.
async fn viewed(
    gateway: &Gateway,
    id: &str,
    token: &str,
    headers: &HeaderMap,
    connection: Connection,
) -> Result<
    (
        std::sync::Arc<PageStore>,
        Page,
        Person,
        AssistantPageLimits,
        PageNetwork,
    ),
    Box<Response>,
> {
    let (store, page, viewer, limits) = asked(gateway, id, headers, connection).await?;
    match store.viewed(token, &page.id, &viewer.id) {
        Ok(network) => Ok((store, page, viewer, limits, network)),
        Err(reason) => {
            store.note(&viewing(&page.id, &viewer.id), reason);
            Err(Box::new(gone()))
        }
    }
}

/// `GET /p/{id}/{token}/f/{path}`: a file of the page. A top-level request is sent to the
/// frame, which carries the bar.
async fn file(
    State(gateway): State<Gateway>,
    UrlPath((id, token, path)): UrlPath<(String, String, String)>,
    Query(query): Query<FileQuery>,
    connection: Option<Extension<ConnectInfo<SocketAddr>>>,
    certificates: Option<Extension<ClientCertificates>>,
    headers: HeaderMap,
) -> Response {
    let base = pages_base(&gateway);
    if top_level(&headers) {
        return match asked(&gateway, &id, &headers, (connection, certificates)).await {
            Ok(_) => see_other(&format!("{base}/p/{}/", percent(&id))),
            Err(refused) => *refused,
        };
    }
    let (store, page, viewer, limits, network) =
        match viewed(&gateway, &id, &token, &headers, (connection, certificates)).await {
            Ok(viewed) => viewed,
            Err(refused) => return *refused,
        };
    let csp = page_csp(&base, network.tighter(limits.network), limits.scripts);
    let Some(mut served) = serve_file(&store, &page, &path, query.source.is_some(), &csp) else {
        store.note(
            &viewing(&page.id, &viewer.id),
            &format!("{path} is not a file of the page"),
        );
        return gone();
    };
    credentialed(&headers, served.headers_mut());
    served
}

/// Lets the page's own script read the answer to a request it made with its credentials: the
/// page is an opaque origin, which sends `Origin: null`, and `*` admits no credentialed request.
/// The address names its view token, which another site cannot read from the frame, so only the
/// page's own script reaches it with a request the gateway answers this way.
fn credentialed(asked: &HeaderMap, answer: &mut HeaderMap) {
    if asked.get(ORIGIN).is_some_and(|origin| origin == "null") {
        answer.insert(
            HeaderName::from_static("access-control-allow-origin"),
            HeaderValue::from_static("null"),
        );
        answer.insert(
            HeaderName::from_static("access-control-allow-credentials"),
            HeaderValue::from_static("true"),
        );
        answer.insert(
            HeaderName::from_static("vary"),
            HeaderValue::from_static("origin"),
        );
    }
}

/// One listed file of `page`, by its format, under `csp`; `None` when there is no such file.
fn serve_file(
    store: &PageStore,
    page: &Page,
    path: &str,
    source: bool,
    csp: &str,
) -> Option<Response> {
    let bytes = store.read_file(page, path)?;
    serve_bytes(page, path, bytes, source, csp)
}

/// `bytes`, the file `path` of `page`, by its format, under `csp`.
fn serve_bytes(
    page: &Page,
    path: &str,
    bytes: Vec<u8>,
    source: bool,
    csp: &str,
) -> Option<Response> {
    let mut headers = page_headers(csp);
    let content_type = |value: &'static str| HeaderValue::from_static(value);
    let body: Vec<u8> = match classify(path) {
        Serve::Html => {
            headers.insert(CONTENT_TYPE, content_type("text/html; charset=utf-8"));
            bytes
        }
        Serve::Markdown if source => {
            headers.insert(CONTENT_TYPE, content_type("text/plain; charset=utf-8"));
            bytes
        }
        Serve::Markdown => {
            let text = String::from_utf8(bytes).ok()?;
            headers.insert(CONTENT_TYPE, content_type("text/html; charset=utf-8"));
            markdown_page(&page.title, &text).into_bytes()
        }
        Serve::Text(kind) | Serve::Asset(kind) => {
            headers.insert(CONTENT_TYPE, content_type(kind));
            bytes
        }
        Serve::Attachment => {
            headers.insert(CONTENT_TYPE, content_type("application/octet-stream"));
            let name: String = path
                .rsplit('/')
                .next()
                .unwrap_or("download")
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
                .collect();
            if let Ok(value) = HeaderValue::from_str(&format!("attachment; filename=\"{name}\"")) {
                headers.insert(CONTENT_DISPOSITION, value);
            }
            bytes
        }
    };
    Some((headers, body).into_response())
}

/// `GET /p/{id}/{token}/data/{name}`: a feed of the page, run as its viewer. A page's script
/// reads it with `fetch(url, {credentials: "include"})`, which sends the page cookie from the
/// page's opaque origin (`Origin: null`); the answer lets that script read it.
async fn feed(
    State(gateway): State<Gateway>,
    UrlPath((id, token, name)): UrlPath<(String, String, String)>,
    connection: Option<Extension<ConnectInfo<SocketAddr>>>,
    certificates: Option<Extension<ClientCertificates>>,
    headers: HeaderMap,
) -> Response {
    let (store, page, viewer, limits, network) =
        match viewed(&gateway, &id, &token, &headers, (connection, certificates)).await {
            Ok(viewed) => viewed,
            Err(refused) => return *refused,
        };
    let base = pages_base(&gateway);
    let mut answer_headers = page_headers(&page_csp(&base, network, limits.scripts));
    credentialed(&headers, &mut answer_headers);
    if network.tighter(limits.network) == PageNetwork::None {
        return (
            StatusCode::FORBIDDEN,
            answer_headers,
            Json(FeedReply::refused("this page may not read live data")),
        )
            .into_response();
    }
    match run_feed(&gateway, &store, &page, &viewer, &limits, &name).await {
        FeedAnswer::Unknown => gone(),
        FeedAnswer::Reply(status, body) => (status, answer_headers, Json(body)).into_response(),
    }
}

/// What reading a feed of a page comes to.
pub(crate) enum FeedAnswer {
    /// The page declares no such feed.
    Unknown,
    /// The status and body to answer with.
    Reply(StatusCode, FeedReply),
}

/// Reads feed `name` of `page` as `viewer`: the one path a feed is read by, for a script in a
/// browser and for a live report in the app alike. The viewer's own permissions answer: the
/// read tool runs with their token, after the page's author is checked to still hold what the
/// feed reads, the viewer has allowed the page's feeds if the page is not theirs, and the
/// viewer's reads this minute are counted.
pub(crate) async fn run_feed(
    gateway: &Gateway,
    store: &PageStore,
    page: &Page,
    viewer: &Person,
    limits: &AssistantPageLimits,
    name: &str,
) -> FeedAnswer {
    let key = viewing(&page.id, &viewer.id);
    let reply = |status: StatusCode, body: FeedReply| FeedAnswer::Reply(status, body);
    if !limits.feeds {
        return reply(
            StatusCode::FORBIDDEN,
            FeedReply::refused("this page may not read live data"),
        );
    }
    if needs_confirmation(page, viewer, limits) {
        store.note(
            &key,
            "a feed asked for before the viewer allowed the page's feeds",
        );
        return reply(
            StatusCode::FORBIDDEN,
            FeedReply::confirm("this page reads your data: allow its feeds on the page's bar"),
        );
    }
    let Some(feed) = page.feeds.iter().find(|feed| feed.name == name) else {
        store.note(&key, &format!("{name} is not a feed of the page"));
        return FeedAnswer::Unknown;
    };
    // The page reads as its viewer, on what its author was allowed to have it read: an author
    // who has lost that since publishing leaves every viewer without the feed.
    let author = crate::person_by_id(gateway, page.person_id.clone()).await;
    if match &author {
        Ok(author) => author_holds(gateway, author, feed).await.is_err(),
        Err(_) => true,
    } {
        store.note(&key, "a feed whose author may no longer read what it reads");
        return reply(
            StatusCode::FORBIDDEN,
            FeedReply::refused("this page's author may no longer read this"),
        );
    }
    if !store.note_read(&key, limits.feed_reads_per_minute.or_max()) {
        return reply(
            StatusCode::TOO_MANY_REQUESTS,
            FeedReply::refused("too many reads this minute"),
        );
    }
    let stand_in = gateway.stand_in(&viewer.id);
    match tools::read_call(gateway, stand_in.token(), &feed.call()).await {
        Ok(tools::Fetched::Value(data)) => {
            reply(StatusCode::OK, FeedReply::Data { data, at: now() })
        }
        Ok(tools::Fetched::Guide(_)) => reply(StatusCode::NOT_FOUND, FeedReply::refused("no data")),
        Err(failed) => match failed.status {
            Some(StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED) => reply(
                StatusCode::FORBIDDEN,
                FeedReply::refused("not allowed to read this"),
            ),
            Some(StatusCode::NOT_FOUND) => {
                reply(StatusCode::NOT_FOUND, FeedReply::refused("not found"))
            }
            _ => reply(
                StatusCode::BAD_GATEWAY,
                FeedReply::refused("the read failed"),
            ),
        },
    }
}

/// What a page's feed route answers: the data, or why not.
#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum FeedReply {
    Data {
        data: OpaqueJson,
        at: f64,
    },
    Refused {
        error: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        confirm: Option<bool>,
    },
}

impl FeedReply {
    fn refused(error: &'static str) -> Self {
        Self::Refused {
            error,
            confirm: None,
        }
    }

    /// A refusal that the viewer can lift by allowing the page's feeds.
    fn confirm(error: &'static str) -> Self {
        Self::Refused {
            error,
            confirm: Some(true),
        }
    }
}

/// Whether `viewer` still has to allow `page`'s feeds: they read as the viewer, so anyone but the
/// page's person is asked once per page, and again after a replace.
pub(crate) fn needs_confirmation(
    page: &Page,
    viewer: &Person,
    limits: &AssistantPageLimits,
) -> bool {
    limits.feeds
        && !page.feeds.is_empty()
        && viewer.id != page.person_id
        && !page.feed_readers.contains(&viewer.id)
}

/// Whether `page`'s feeds read as `viewer`, who is not its person and has allowed them.
fn reads_as_viewer(page: &Page, viewer: &Person, limits: &AssistantPageLimits) -> bool {
    limits.feeds
        && !page.feeds.is_empty()
        && viewer.id != page.person_id
        && page.feed_readers.contains(&viewer.id)
}

/// `POST /p/{id}/{token}/withdraw`: the viewer stops the page's feeds reading their data, until
/// they allow them again. Audited, under the view token the frame named for this viewer.
async fn withdraw(
    State(gateway): State<Gateway>,
    UrlPath((id, token)): UrlPath<(String, String)>,
    connection: Option<Extension<ConnectInfo<SocketAddr>>>,
    certificates: Option<Extension<ClientCertificates>>,
    headers: HeaderMap,
) -> Response {
    if headers
        .get("sec-fetch-site")
        .is_some_and(|site| site == "cross-site")
    {
        return gone();
    }
    let (store, page, viewer, _limits, network) =
        match viewed(&gateway, &id, &token, &headers, (connection, certificates)).await {
            Ok(viewed) => viewed,
            Err(refused) => return *refused,
        };
    if page.feed_readers.contains(&viewer.id) {
        if super::audit(
            &gateway,
            &viewer,
            "moneypenny.page.feeds_withdrawn",
            String::new(),
            Some(RESOURCE.to_owned()),
            &page.id,
        )
        .await
        .is_err()
        {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        if store.withdraw_feeds(&page.id, &viewer.id).is_err() {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
    }
    see_other(&format!(
        "{}/p/{}/?network={}",
        pages_base(&gateway),
        percent(&page.id),
        network.as_str()
    ))
}

/// `POST /p/{id}/{token}/confirm`: the viewer lets the page's feeds read their data. Audited
/// before it is recorded, and only under the view token the frame named for this viewer, which
/// another site cannot know. It answers with the frame again.
async fn confirm(
    State(gateway): State<Gateway>,
    UrlPath((id, token)): UrlPath<(String, String)>,
    connection: Option<Extension<ConnectInfo<SocketAddr>>>,
    certificates: Option<Extension<ClientCertificates>>,
    headers: HeaderMap,
) -> Response {
    if headers
        .get("sec-fetch-site")
        .is_some_and(|site| site == "cross-site")
    {
        return gone();
    }
    let (store, page, viewer, limits, network) =
        match viewed(&gateway, &id, &token, &headers, (connection, certificates)).await {
            Ok(viewed) => viewed,
            Err(refused) => return *refused,
        };
    if allow_feeds(&gateway, &store, &page, &viewer, &limits)
        .await
        .is_err()
    {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    see_other(&format!(
        "{}/p/{}/?network={}",
        pages_base(&gateway),
        percent(&page.id),
        network.as_str()
    ))
}

/// Lets `page`'s feeds read `viewer`'s data, when they still have to allow them: audited
/// before it is recorded.
///
/// # Errors
///
/// The allowance could not be audited or recorded, and nothing is allowed.
pub(crate) async fn allow_feeds(
    gateway: &Gateway,
    store: &PageStore,
    page: &Page,
    viewer: &Person,
    limits: &AssistantPageLimits,
) -> Result<(), ()> {
    if !needs_confirmation(page, viewer, limits) {
        return Ok(());
    }
    let names = feeds_text(page);
    if super::audit(
        gateway,
        viewer,
        "moneypenny.page.feeds_allowed",
        String::new(),
        Some(RESOURCE.to_owned()),
        &format!("{} {names}", page.id),
    )
    .await
    .is_err()
    {
        store.note(
            &viewing(&page.id, &viewer.id),
            "an allowance that could not be audited",
        );
        return Err(());
    }
    store
        .confirm_feeds(&page.id, &viewer.id)
        .map(|_| ())
        .map_err(|_| ())
}

/// The feeds of `page` as the audit of an allowance records them: each tool and its input.
pub(crate) fn feeds_text(page: &Page) -> String {
    page.feeds
        .iter()
        .map(|feed| format!("{} {}", feed.tool, feed.input_json()))
        .collect::<Vec<_>>()
        .join("; ")
}

/// The page a public link opens, while public links are allowed, with the live
/// `[assistant.pages]`.
async fn public_page(gateway: &Gateway, token: &str) -> Option<(Page, AssistantPageLimits)> {
    let store = gateway.pages.clone()?;
    let limits = page_limits(gateway).await?;
    if !limits.public {
        return None;
    }
    Some((store.public(token)?, limits))
}

/// `GET /s/{token}/`: a public link's frame, for anyone holding it; its bar says it is public.
async fn public_frame(State(gateway): State<Gateway>, UrlPath(token): UrlPath<String>) -> Response {
    let Some((page, limits)) = public_page(&gateway, &token).await else {
        return gone();
    };
    let network = limits.network;
    let mut response =
        frame_html(&page, &Viewing::Public, "", "f/", (&limits, network), None).into_response();
    *response.headers_mut() = frame_headers(&pages_base(&gateway));
    response
}

/// `GET /s/{token}/f/{path}`: a file of a public page, under the deployment's network profile.
/// A public link has no feed: nobody signed in to read with.
async fn public_file(
    State(gateway): State<Gateway>,
    UrlPath((token, path)): UrlPath<(String, String)>,
    Query(query): Query<FileQuery>,
    headers: HeaderMap,
) -> Response {
    let Some((page, limits)) = public_page(&gateway, &token).await else {
        return gone();
    };
    let Some(store) = gateway.pages.clone() else {
        return gone();
    };
    let base = pages_base(&gateway);
    if top_level(&headers) {
        return see_other(&format!("{base}/s/{token}/"));
    }
    let csp = page_csp(&base, limits.network, limits.scripts);
    let Some(served) = serve_file(&store, &page, &path, query.source.is_some(), &csp) else {
        return gone();
    };
    served
}

/// The Operation `feed` names in its input and the action that reads the tool's answer there. A
/// read tool that lists what its caller may see answers `200` with an empty list to a person who
/// holds nothing, so a feed must name where it reads.
fn feed_scope(feed: &Feed) -> Result<(&'static str, String), String> {
    let input = feed
        .input
        .0
        .read::<FeedScopeArgs>()
        .map_err(|why| format!("feed {}: could not read its scope: {why}", feed.name))?;
    let operation = |action: &'static str| {
        input
            .operation_id
            .as_ref()
            .filter(|id| !id.is_empty())
            .map(|id| (action, id.clone()))
    };
    let found = match feed.tool.as_str() {
        "audit" | "timeline" => operation("audit.read"),
        // With `subject`, `action` and `resource` the tool checks someone else's access to
        // another resource, which `operation_id` does not name.
        "access"
            if input.subject.is_some() || input.action.is_some() || input.resource.is_some() =>
        {
            None
        }
        "access" => operation("access.read"),
        "agent_roles"
        | "attention"
        | "class_authorizations"
        | "green_ink"
        | "held_briefs"
        | "issue_proposals"
        | "mission"
        | "mission_proposals"
        | "missions"
        | "reports" => operation("mission.read"),
        "charges" => input
            .scope
            .as_deref()
            .and_then(|scope| scope.strip_prefix("operation:"))
            .map(|id| ("mission.read", id.to_owned())),
        _ => None,
    };
    found.ok_or_else(|| {
        format!(
            "feed {}: {} must name the operation_id it reads, because a page reads as each viewer \
             and a list of what the person may see proves nothing about what the viewer may",
            feed.name, feed.tool
        )
    })
}

/// Whether `author` holds the read action of `feed` on the Operation it names.
///
/// # Errors
///
/// The feed and why, in words for her.
async fn author_holds(gateway: &Gateway, author: &Person, feed: &Feed) -> Result<(), String> {
    let (action, id) = feed_scope(feed)?;
    let allowed = match ai6_diptel::OperationId::new(id.clone()) {
        Ok(operation) => {
            crate::authorize_operation_action(gateway, author.clone(), &operation, action)
                .await
                .is_ok()
        }
        Err(_) => false,
    };
    if allowed {
        Ok(())
    } else {
        Err(format!(
            "feed {}: the person does not hold {action} on {id}, so a page may not read {} there \
             for anyone",
            feed.name, feed.tool
        ))
    }
}

/// Refuses a feed that `person`, whose page it is, may not read: each names a scope, the person
/// holds the tool's read action there, and the read as the person answers. A page reads as each
/// viewer, so one who could not read it themselves must not be able to have a page do it for
/// another.
///
/// # Errors
///
/// The feed and why, in words for her.
pub(crate) async fn author_runs_feeds(
    gateway: &Gateway,
    person: &str,
    feeds: &[Feed],
) -> Result<(), String> {
    let Ok(author) = crate::person_by_id(gateway, person.to_owned()).await else {
        return Err("the person could not be found, so the feeds could not be checked".to_owned());
    };
    let stand_in = gateway.stand_in(person);
    for feed in feeds {
        author_holds(gateway, &author, feed).await?;
        if let Err(failed) = tools::read_call(gateway, stand_in.token(), &feed.call()).await {
            return Err(match failed.status {
                Some(StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED | StatusCode::NOT_FOUND) => {
                    format!(
                        "feed {}: the person may not read {} with that input, so a page may \
                         not read it for anyone",
                        feed.name, feed.tool
                    )
                }
                _ => format!(
                    "feed {}: {} could not be read as the person, so the feed could not be \
                     checked",
                    feed.name, feed.tool
                ),
            });
        }
    }
    Ok(())
}

/// Checks the declared feeds of a dashboard: each a read tool with input its schema accepts, at
/// most `limits.max_feeds`, distinct names.
pub(crate) fn check_feeds(feeds: &[Feed], limits: &AssistantPageLimits) -> Result<(), String> {
    if !limits.feeds {
        return Err("this deployment turns live feeds off".to_owned());
    }
    if !limits.max_feeds.allows(feeds.len()) {
        return Err(format!(
            "a dashboard may declare {} feeds",
            limits.max_feeds
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for feed in feeds {
        let name_ok = !feed.name.is_empty()
            && feed.name.len() <= 64
            && feed
                .name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
        if !name_ok || !seen.insert(feed.name.as_str()) {
            return Err(format!(
                "feed name {:?} is not a distinct name of letters, digits, - or _",
                feed.name
            ));
        }
        let Some(tool) = tools::read_tools()
            .iter()
            .find(|tool| tool.name == feed.tool && tool.name != "field_guide")
        else {
            return Err(format!(
                "{:?} is not a read tool a feed may use; feeds read, they never propose or send",
                feed.tool
            ));
        };
        tool.validate(&feed.call())
            .map_err(|problem| format!("feed {}: {problem}", feed.name))?;
        feed_scope(feed)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
