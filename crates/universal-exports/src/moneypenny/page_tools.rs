//! Moneypenny's page tools (`publish_page`, `unpublish_page`, `pages`), the Stations' upload
//! routes and the person's own routes to their pages.
//!
//! Audit comes first: `moneypenny.page.published` is recorded before the page exists, so no
//! audit means no page.

use std::collections::BTreeMap;

use ai6::{AssistantPageFile, AssistantPageLimits, page_call_digest};
use axum::Json;
use axum::body::Body;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use coqui_acp_api::mcp::{ToolCall, ToolInfo};
use guatiao::{FromValue, Schema};
use serde::Deserialize;
use serde_json::{Value, json};

use super::actions;
use super::mcp::{self, NoArguments};
use super::pages::{self, Feed, Kind, Page, PageStore, Prepared, Serve, classify};
use super::store::{Entry, Role};
use super::tools::{self, Outcome};
use super::{Assistant, Granted, assistant_settings, audit, cut, now};
use crate::{ApiError, Gateway, bearer, resolve_signed_in};

use super::pages::RESOURCE;

pub(crate) const PUBLISH: &str = "publish_page";

/// The route that confirms the held replacement of page `id`.
pub(crate) fn replacement_path(id: &str) -> String {
    format!("/v1/user/pages/{}/replacement", tools::encode(id))
}
pub(crate) const UNPUBLISH: &str = "unpublish_page";
pub(crate) const LIST: &str = "pages";

pub(crate) const PUBLISH_DESCRIPTION: &str = "Publish a page the person opens in a browser tab \
    outside the app. kind is dashboard (reads live data through feeds, each a read tool with \
    fixed input, run with the viewer's own permissions; a script in a file at the top of the \
    bundle fetches each as data/NAME, so no file may be under a top-level data/ directory; a \
    script fetches a feed, or a file of the page, with fetch(url, {credentials: 'include'})), \
    report (a snapshot of data you put in \
    the files; make one only when the person asks for a report) or file (one file shown by its \
    format: a log, CSV, Markdown, an image). Give path (a file or a directory under personal/ \
    or scratch/; a bundle's entry is index.html unless entry names another) or content (one \
    inline text file of the given format). replace takes your earlier page's id; replacing a \
    page that is shared or has a public link is only a proposal the person confirms, and until \
    they do the page others see is unchanged. A page lasts \
    a day unless the person remembers it. Say what you made and that the person opens it from \
    its card.";

pub(crate) const UNPUBLISH_DESCRIPTION: &str = "Delete a page you published, by its id.";
pub(crate) const LIST_DESCRIPTION: &str = "List the person's pages: id, kind, title, size and \
    expiry.";

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct PublishArgs {
    kind: PublishKind,
    /// What the page is, in a few words.
    title: String,
    /// A file or directory under personal/ or scratch/.
    path: Option<String>,
    /// One inline text file, instead of a path.
    content: Option<String>,
    format: Option<InlineFormat>,
    /// A bundle's first page (default index.html).
    entry: Option<String>,
    /// The id of your earlier page this one replaces.
    replace: Option<String>,
    feeds: Option<Vec<Feed>>,
}

struct PublishKind(Kind);

impl FromValue for PublishKind {
    const KINDS: guatiao::Kinds = guatiao::Kinds::STRING;

    fn from_value(value: &guatiao::Value) -> Result<Self, guatiao::MapError> {
        let kind = <&str>::try_from(value)?;
        Kind::parse(kind)
            .map(Self)
            .ok_or_else(|| guatiao::MapError::bad_value("dashboard, report or file"))
    }
}

impl Schema for PublishKind {
    fn kind(alloc: guatiao::Alloc) -> guatiao::schema::KindBuilder {
        Kind::kind(alloc)
    }
}

#[derive(Clone, Copy, FromValue, Schema)]
#[map(rename_all = "lowercase")]
enum InlineFormat {
    Html,
    Markdown,
    Text,
    Csv,
    Json,
    Svg,
}

impl InlineFormat {
    fn file_name(self) -> &'static str {
        match self {
            Self::Html => "index.html",
            Self::Markdown => "index.md",
            Self::Text => "page.txt",
            Self::Csv => "page.csv",
            Self::Json => "page.json",
            Self::Svg => "page.svg",
        }
    }
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct UnpublishArgs {
    /// The page's id.
    id: String,
}

pub(super) fn listings() -> [ToolInfo; 3] {
    [
        mcp::taking_with::<PublishArgs>(
            PUBLISH,
            PUBLISH_DESCRIPTION,
            false,
            Some(false),
            |schema| {
                // The page record labels its kinds for display. The tool lists just their names.
                schema
                    .property_mut("kind")
                    .expect("publishing takes a kind")
                    .remove_extra(guatiao::schema::vocab::X_ENUM_LABELS);
            },
        ),
        mcp::taking::<UnpublishArgs>(UNPUBLISH, UNPUBLISH_DESCRIPTION, false, Some(false)),
        mcp::taking::<NoArguments>(LIST, LIST_DESCRIPTION, true, Some(false)),
    ]
}

pub(super) async fn run(
    assistant: &Assistant,
    gateway: &Gateway,
    granted: &Granted,
    call: &ToolCall,
) -> Outcome {
    match call.name.as_str() {
        PUBLISH if gateway.pages.is_none() => refused("this gateway keeps no pages"),
        UNPUBLISH if gateway.pages.is_none() => Outcome::error("This gateway keeps no pages."),
        PUBLISH => match mcp::arguments(call).and_then(|args| {
            mcp::check_hidden_text(call)?;
            Ok(args)
        }) {
            Ok(args) => assistant.publish_page(gateway, granted, args).await,
            Err(why) => Outcome::invalid_input(why),
        },
        UNPUBLISH => match mcp::arguments(call) {
            Ok(args) => assistant.unpublish_page(gateway, granted, args).await,
            Err(why) => Outcome::invalid_input(why),
        },
        LIST => match call.arguments::<NoArguments>() {
            Ok(args) => assistant.list_pages(gateway, granted, args).await,
            Err(why) => Outcome::error(why),
        },
        _ => Outcome::error("There is no such page tool."),
    }
}

fn refused(reason: impl Into<String>) -> Outcome {
    Outcome::error(format!("Nothing was published: {}", reason.into()))
}

impl Assistant {
    /// Runs `publish_page`: checks the input against the quotas, takes the files (inline, or
    /// from the Station's upload), audits, then stores the page and shows the person its card.
    #[allow(clippy::too_many_lines)]
    async fn publish_page(
        &self,
        gateway: &Gateway,
        granted: &Granted,
        input: PublishArgs,
    ) -> Outcome {
        let Some(store) = gateway.pages.clone() else {
            return refused("this gateway keeps no pages");
        };
        let Ok(settings) = assistant_settings(gateway).await else {
            return refused("the roster could not be read");
        };
        let limits = settings.pages().clone();
        let Ok(person) = resolve_signed_in(gateway, &granted.bearer).await else {
            return refused("the person's sign-in has ended");
        };
        let kind = input.kind.0;
        let title = input.title.trim().to_owned();
        if title.is_empty()
            || !limits.title_chars.allows(title.chars().count())
            || title.chars().any(char::is_control)
        {
            return refused(format!(
                "the title is 1 to {} characters without control characters",
                limits.title_chars
            ));
        }
        let feeds = input.feeds.unwrap_or_default();
        if kind != Kind::Dashboard && !feeds.is_empty() {
            return refused(format!(
                "a {} has no feeds; only a dashboard reads live data",
                kind.as_str()
            ));
        }
        if !feeds.is_empty()
            && let Err(reason) = pages::check_feeds(&feeds, &limits)
        {
            return refused(reason);
        }
        if !feeds.is_empty()
            && let Err(reason) = pages::author_runs_feeds(gateway, &person.id, &feeds).await
        {
            return refused(reason);
        }
        // The page this one replaces keeps its id, shares and card.
        let previous = match input.replace.as_deref() {
            None => None,
            Some(id) => match store.get(id) {
                Some(page) if page.person_id == person.id => Some(page),
                _ => return refused(format!("there is no page {id} of yours to replace")),
            },
        };
        // The files.
        let files: BTreeMap<String, Vec<u8>> =
            match (input.path.as_deref(), input.content.as_deref()) {
                (Some(path), None) => {
                    let digest = page_call_digest(path);
                    match store
                        .claim(&granted.conversation_id, &digest, limits.upload_wait.0)
                        .await
                    {
                        Ok(files) => files,
                        Err(reason) => return refused(reason),
                    }
                }
                (None, Some(content)) => {
                    let Some(name) = input.format.map(InlineFormat::file_name) else {
                        return refused(
                            "content needs a format: html, markdown, text, csv, json or svg",
                        );
                    };
                    if !limits.inline_bytes.allows(content.len()) {
                        return refused(format!(
                            "inline content is at most {} bytes; write a file and give its path",
                            limits.inline_bytes
                        ));
                    }
                    BTreeMap::from([(name.to_owned(), content.as_bytes().to_vec())])
                }
                _ => return refused("give a path or content, not both and not neither"),
            };
        for (path, bytes) in &files {
            if matches!(
                classify(path),
                Serve::Html | Serve::Markdown | Serve::Text(_)
            ) && std::str::from_utf8(bytes).is_err()
            {
                return refused(format!("{path} is not UTF-8 text"));
            }
        }
        if kind == Kind::File && files.len() != 1 {
            return refused("a file page is one file; publish a dashboard or report for a bundle");
        }
        let entry = match input.entry.as_deref() {
            Some(entry) => entry.to_owned(),
            None if files.contains_key("index.html") => "index.html".to_owned(),
            None if files.len() == 1 => files.keys().next().cloned().unwrap_or_default(),
            None => return refused("a bundle needs an index.html, or entry naming its first page"),
        };
        if !files.contains_key(&entry) {
            return refused(format!("the entry {entry} is not one of the files"));
        }
        let at = now();
        let id = previous
            .as_ref()
            .map_or_else(PageStore::new_id, |page| page.id.clone());
        let page = Page {
            id,
            person_id: person.id.clone(),
            conversation_id: granted.conversation_id.clone(),
            kind,
            title,
            entry,
            files: files
                .iter()
                .map(|(path, bytes)| pages::FileMeta {
                    path: path.clone(),
                    bytes: bytes.len() as u64,
                    sha256: pages::sha256_hex(bytes),
                })
                .collect(),
            bytes: files.values().map(|bytes| bytes.len() as u64).sum(),
            created_at: at,
            expires_at: Some(at + limits.default_ttl.0.as_secs_f64()),
            feeds,
            shares: previous
                .as_ref()
                .map(|page| page.shares.clone())
                .unwrap_or_default(),
            public: previous.as_ref().and_then(|page| page.public.clone()),
            feed_readers: Vec::new(),
            marks: self
                .desk()
                .store
                .owned(&granted.conversation_id, &granted.person_id)
                .map(|conversation| conversation.memory_marks.clone())
                .unwrap_or_default(),
        };
        let prepared = match store.prepare(page, &files, &limits) {
            Ok(prepared) => prepared,
            Err(reason) => return refused(reason),
        };
        // Changing what a public link or a share shows is the person's act: the replacement
        // waits as a draft for their Confirm, and the page keeps showing what it showed. A
        // person's own agent, which runs on their machine and not on Moneypenny's side of the
        // gateway, publishes nothing by itself: every page it makes waits the same way.
        let from_link = granted.station.starts_with("link:");
        if from_link
            || previous
                .as_ref()
                .is_some_and(|page| page.public.is_some() || !page.shares.is_empty())
        {
            let preview = format!(
                "{}/p/{}/draft/",
                pages::pages_base(gateway),
                pages::percent(&prepared.page.id)
            );
            return self.propose_replacement(
                granted,
                &store,
                previous.as_ref(),
                prepared,
                &preview,
            );
        }
        let target = format!(
            "{} {} {} bytes, conversation {}",
            prepared.page.id,
            prepared.page.kind.as_str(),
            prepared.page.bytes,
            granted.conversation_id,
        );
        if prepared.page.public.is_some()
            && let Err(reason) = audit(
                gateway,
                &person,
                "moneypenny.page.public",
                String::new(),
                Some(RESOURCE.to_owned()),
                &format!("{} on, kept by a replace", prepared.page.id),
            )
            .await
        {
            store.discard(prepared);
            return refused(reason);
        }
        if let Err(reason) = audit(
            gateway,
            &person,
            "moneypenny.page.published",
            String::new(),
            Some(RESOURCE.to_owned()),
            &target,
        )
        .await
        {
            store.discard(prepared);
            return refused(reason);
        }
        let page = match store.commit(prepared) {
            Ok(page) => page,
            Err(error) => return refused(format!("the page could not be stored: {error}")),
        };
        let max_entries = self.config().bounds();
        {
            let mut desk = self.desk();
            if let Some(conversation) = desk
                .store
                .owned(&granted.conversation_id, &granted.person_id)
            {
                conversation.push(
                    Entry {
                        role: Role::Page,
                        text: page.title.clone(),
                        at: now(),
                        data: Some(super::store::EntryData::Page(page.entry())),
                    },
                    max_entries,
                );
            }
        }
        Outcome {
            text: format!(
                "Published as {}: {}. The person opens it from its card in the app{}.",
                page.id,
                page.title,
                match page.expires_at {
                    Some(_) => "; it is kept for a day unless they remember it".to_owned(),
                    None => String::new(),
                }
            ),
            is_error: false,
        }
    }

    /// Holds `prepared`, a new page or the replacement of `previous`, as a draft and shows the
    /// person a proposal to confirm it. Nothing anyone sees changes until they do.
    fn propose_replacement(
        &self,
        granted: &Granted,
        store: &PageStore,
        previous: Option<&Page>,
        prepared: Prepared,
        preview: &str,
    ) -> Outcome {
        let id = prepared.page.id.clone();
        let digest = prepared.digest();
        let made = format!(
            "{:?}, {} file(s) and {} feed(s)",
            prepared.page.title,
            prepared.page.files.len(),
            prepared.page.feeds.len(),
        );
        let summary = match previous {
            Some(previous) => {
                let seen_by = match (previous.public.is_some(), previous.shares.len()) {
                    (false, 0) => "only by you".to_owned(),
                    (true, 0) => "through its public link".to_owned(),
                    (true, shares) => format!("through its public link and {shares} share(s)"),
                    (false, shares) => format!("through {shares} share(s)"),
                };
                format!(
                    "Replace page {id} ({:?}, now seen {seen_by}) with {made}; until you \
                     confirm, the old page stays as it is. Preview, which only you can open: \
                     {preview}",
                    previous.title,
                )
            }
            None => format!("Publish page {id}: {made}. It is not published until you confirm."),
        };
        let call = tools::Call {
            method: axum::http::Method::POST,
            path: replacement_path(&id),
            body: Some(
                ai6::wire::OpaqueJson::capture(json!({"digest": digest}))
                    .expect("a digest is written as JSON"),
            ),
        };
        // The proposal comes first: a draft no proposal names is thrown away by the next sweep.
        let recorded = self.record_page_proposal(granted, PUBLISH, call, &summary);
        if recorded {
            store.hold_draft(prepared);
        } else {
            store.discard(prepared);
            return refused(
                "the replacement could not be proposed: the conversation is gone or too many \
                 proposals wait for the person",
            );
        }
        Outcome {
            text: format!(
                "Proposed as page {id}: {summary}. Nothing is published or changed yet. The \
                 person confirms or cancels it in the app; you will be told which."
            ),
            is_error: false,
        }
    }

    /// Records a proposal of `tool` to call `call`, which the person confirms in the app;
    /// false when the conversation is gone or too many proposals wait.
    fn record_page_proposal(
        &self,
        granted: &Granted,
        tool: &'static str,
        call: tools::Call,
        summary: &str,
    ) -> bool {
        let proposal = actions::Proposal {
            id: format!("proposal-{}", uuid::Uuid::new_v4().simple()),
            tool,
            draft: actions::Draft {
                call,
                scope: actions::Scope::Resource(RESOURCE.to_owned()),
                action: actions::ROUTE_DECIDES,
                summary: summary.to_owned(),
            },
            status: "pending",
            created_at: now(),
            run: super::digest(&granted.bearer),
            result: None,
            receipt: None,
            work: None,
            cable: None,
            own_cable: None,
            evidence: actions::Evidence::default(),
            guard: None,
        };
        let mut desk = self.desk();
        desk.store
            .owned(&granted.conversation_id, &granted.person_id)
            .is_some_and(|conversation| {
                super::record_proposal(
                    conversation,
                    proposal,
                    self.config().bounds(),
                    &self.config().gateway,
                )
            })
    }

    /// Runs `unpublish_page`.
    async fn unpublish_page(
        &self,
        gateway: &Gateway,
        granted: &Granted,
        input: UnpublishArgs,
    ) -> Outcome {
        let Some(store) = gateway.pages.clone() else {
            return Outcome::error("This gateway keeps no pages.");
        };
        let id = input.id.as_str();
        let Ok(person) = resolve_signed_in(gateway, &granted.bearer).await else {
            return Outcome::error("The person's sign-in has ended.");
        };
        match store.get(id) {
            Some(page) if page.person_id == person.id => {}
            _ => return Outcome::error(format!("There is no page {id} of the person's.")),
        }
        // A person's own agent deletes nothing by itself: the person confirms it.
        if granted.station.starts_with("link:") {
            let call = tools::Call {
                method: axum::http::Method::DELETE,
                path: format!("/v1/user/pages/{}", tools::encode(id)),
                body: None,
            };
            let summary = format!("Delete page {id}.");
            return if self.record_page_proposal(granted, UNPUBLISH, call, &summary) {
                Outcome {
                    text: format!(
                        "Proposed deleting {id}. Nothing is deleted yet; the person confirms or \
                         cancels it in the app."
                    ),
                    is_error: false,
                }
            } else {
                Outcome::error(
                    "The deletion could not be proposed: the conversation is gone or too many \
                     proposals wait for the person.",
                )
            };
        }
        if let Err(reason) = audit(
            gateway,
            &person,
            "moneypenny.page.deleted",
            String::new(),
            Some(RESOURCE.to_owned()),
            &format!("{id} by Moneypenny"),
        )
        .await
        {
            return Outcome::error(reason);
        }
        store.delete(id);
        Outcome {
            text: format!("Deleted {id}."),
            is_error: false,
        }
    }

    /// Runs `pages`: the person's pages.
    async fn list_pages(&self, gateway: &Gateway, granted: &Granted, _: NoArguments) -> Outcome {
        let Some(store) = gateway.pages.clone() else {
            return Outcome::error("This gateway keeps no pages.");
        };
        let pages = store.of(&granted.person_id);
        let list: Vec<_> = pages.iter().map(Page::entry).collect();
        Outcome {
            text: tools::wrap("pages", &list, self.config().gateway.result_chars),
            is_error: false,
        }
    }
}

// ---------------------------------------------------------------------------------------
// Stations
// ---------------------------------------------------------------------------------------

#[derive(Deserialize)]
pub(crate) struct UploadQuery {
    station: String,
    conversation: String,
}

/// `PUT /v1/station/assistant/pages/{digest}/{path}?station=&conversation=`: one file of the
/// page the Station is publishing for that call; the body is the file's bytes, held to
/// `[assistant.pages] max_file_bytes` on this route only.
pub(crate) async fn upload(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    UrlPath((digest, path)): UrlPath<(String, String)>,
    Query(query): Query<UploadQuery>,
    body: Body,
) -> Result<StatusCode, ApiError> {
    gateway.authenticate_station(bearer(&headers)?)?;
    let assistant = gateway.assistant().ok_or_else(ApiError::not_found)?;
    let store = gateway.pages.clone().ok_or_else(ApiError::not_found)?;
    assistant.run_by(&query.station, &query.conversation)?;
    let limits = page_limits(&gateway).await?;
    let bytes = axum::body::to_bytes(body, limits.max_file_bytes.or_max())
        .await
        .map_err(|_| ApiError::payload_too_large())?;
    store
        .stage_file(
            &query.station,
            &query.conversation,
            &digest,
            &path,
            bytes.to_vec(),
            &limits,
        )
        .map_err(|_| ApiError::bad_request())?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Done {
    files: Option<Vec<AssistantPageFile>>,
    refused: Option<String>,
}

/// `POST /v1/station/assistant/pages/{digest}/done?station=&conversation=`: the manifest of
/// what was sent, or why nothing was.
pub(crate) async fn done(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    UrlPath(digest): UrlPath<String>,
    Query(query): Query<UploadQuery>,
    Json(done): Json<Done>,
) -> Result<StatusCode, ApiError> {
    gateway.authenticate_station(bearer(&headers)?)?;
    let assistant = gateway.assistant().ok_or_else(ApiError::not_found)?;
    let store = gateway.pages.clone().ok_or_else(ApiError::not_found)?;
    assistant.run_by(&query.station, &query.conversation)?;
    let limits = page_limits(&gateway).await?;
    let outcome = match (done.files, done.refused) {
        (Some(files), None) => Ok(files),
        (None, Some(reason)) => Err(cut(&reason, 512)),
        _ => return Err(ApiError::bad_request()),
    };
    store
        .stage_done(
            &query.station,
            &query.conversation,
            &digest,
            outcome,
            &limits,
        )
        .map_err(|_| ApiError::bad_request())?;
    Ok(StatusCode::NO_CONTENT)
}

async fn page_limits(gateway: &Gateway) -> Result<AssistantPageLimits, ApiError> {
    assistant_settings(gateway)
        .await
        .map(|settings| settings.pages().clone())
        .map_err(|_| ApiError::unavailable())
}

// ---------------------------------------------------------------------------------------
// The person
// ---------------------------------------------------------------------------------------

/// `GET /v1/user/pages`: the person's own pages, newest first, then the pages shared with them,
/// each naming whose it is.
pub(crate) async fn list(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let person = resolve_signed_in(&gateway, bearer(&headers)?).await?;
    let store = gateway.pages.clone().ok_or_else(ApiError::not_found)?;
    let limits = page_limits(&gateway).await?;
    let base = pages::pages_base(&gateway);
    let mut listed: Vec<Value> = store
        .of(&person.id)
        .iter()
        .map(|page| page.summary_with_link(&base))
        .collect();
    for page in store.shared_by_others(&person.id) {
        if pages::may_view(&gateway, &page, &person, &limits).await {
            listed.push(page.summary_for(&person.id));
        }
    }
    Ok(Json(Value::Array(listed)))
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub(crate) struct OpenRequest {
    network: Option<String>,
    /// `false` for the plain address, for a browser that already holds the page cookie.
    handoff: Option<bool>,
}

/// `POST /v1/user/pages/{id}/open {network?, handoff?}`: where the page opens, `{url, expires_at}`:
/// its own address, with the network asked for and a hand-off, a single-use token that signs a
/// browser with no page cookie in to the page as this login, `expires_at` when it ends
/// (`handoff_ttl`). With `handoff: false`, the plain address, which any request that names a person
/// who may read the page opens, and `expires_at` when an opening from it lasts until (`open_ttl`,
/// or until the page goes). Only the person whose page it is, or someone a share names, may ask; any other gets 404,
/// an administrator included.
pub(crate) async fn open(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    request: Option<Json<OpenRequest>>,
) -> Result<Response, ApiError> {
    let token = bearer(&headers)?;
    let person = resolve_signed_in(&gateway, token).await?;
    let store = gateway.pages.clone().ok_or_else(ApiError::not_found)?;
    let page = store.get(&id).ok_or_else(ApiError::not_found)?;
    let limits = page_limits(&gateway).await?;
    if !pages::may_view(&gateway, &page, &person, &limits).await {
        return Err(ApiError::not_found());
    }
    let request = request.map_or_else(OpenRequest::default, |Json(request)| request);
    let network = match request.network.as_deref() {
        None => None,
        Some(network @ ("none" | "own" | "open")) => Some(network.to_owned()),
        Some(_) => return Err(ApiError::bad_request()),
    };
    let mut expires = now() + limits.open_ttl.0.as_secs_f64();
    if let Some(end) = page.expires_at {
        expires = expires.min(end);
    }
    let mut url = format!(
        "{}/p/{}/",
        pages::pages_base(&gateway),
        pages::percent(&page.id)
    );
    if let Some(network) = &network {
        url.push_str(&format!("?network={network}"));
    }
    if request.handoff == Some(false) {
        return Ok(Json(json!({"url": url, "expires_at": expires})).into_response());
    }
    // The login of the bearer that asked: the page cookie will name it, and end with it.
    let digest = crate::access_token_digest(token);
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let login = tokio::task::spawn_blocking(move || registry.find_access_token(&digest))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?
        .ok_or_else(ApiError::unauthorized)?;
    audit(
        &gateway,
        &person,
        "moneypenny.page.handoff",
        String::new(),
        Some(RESOURCE.to_owned()),
        &page.id,
    )
    .await
    .map_err(|_| ApiError::unavailable())?;
    let ends = (now() + limits.handoff_ttl.0.as_secs_f64()).min(expires);
    // A browser asking (it sends `Origin`) is given a cookie the hand-off needs back, so the
    // address works in that browser only, not in one a link was sent to.
    let nonce = headers.contains_key(axum::http::header::ORIGIN).then(|| {
        format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        )
    });
    let cookie = nonce.as_deref().and_then(|nonce| {
        crate::page_access::hand_cookie(&gateway, nonce, limits.handoff_ttl.0.as_secs_f64())
    });
    let binder = cookie.is_some().then(|| nonce.clone()).flatten();
    let handoff = store.hand_off(
        pages::Handoff {
            page: page.id.clone(),
            person: person.id.clone(),
            sign_in: login.sign_in().unwrap_or(login.token_id()).to_owned(),
            binder: binder
                .as_ref()
                .map(|nonce| pages::sha256_hex(nonce.as_bytes())),
            expires: ends,
        },
        limits.handoffs.or_max(),
    );
    let joint = if network.is_some() { '&' } else { '?' };
    url.push_str(&format!("{joint}handoff={handoff}"));
    let mut response = Json(json!({"url": url, "expires_at": ends})).into_response();
    crate::page_access::append(response.headers_mut(), cookie);
    Ok(response)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RememberRequest {
    remember: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReplacementRequest {
    digest: String,
}

/// `POST /v1/user/pages/{id}/replacement {digest}`: the person confirms the replacement of
/// their page that publish_page held as a draft, the one `digest` names. Its shares and public
/// link are the page's now. Only the page's person; without a draft, or for another, it is a
/// page that does not exist.
pub(crate) async fn replacement(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    Json(request): Json<ReplacementRequest>,
) -> Result<Json<Value>, ApiError> {
    let person = resolve_signed_in(&gateway, bearer(&headers)?).await?;
    let store = gateway.pages.clone().ok_or_else(ApiError::not_found)?;
    match store.get(&id) {
        Some(page) if page.person_id == person.id => {}
        // A page its person's own agent proposed, not yet there.
        None if store
            .draft(&id)
            .is_some_and(|draft| draft.person_id == person.id) => {}
        _ => return Err(ApiError::not_found()),
    }
    let draft = store
        .take_draft(&id, &request.digest)
        .ok_or_else(ApiError::not_found)?;
    let audited = async {
        if draft.page.public.is_some() {
            audit(
                &gateway,
                &person,
                "moneypenny.page.public",
                String::new(),
                Some(RESOURCE.to_owned()),
                &format!("{id} on, kept by a replace the person confirmed"),
            )
            .await?;
        }
        audit(
            &gateway,
            &person,
            "moneypenny.page.published",
            String::new(),
            Some(RESOURCE.to_owned()),
            &format!(
                "{id} {} {} bytes, a replacement the person confirmed",
                draft.page.kind.as_str(),
                draft.page.bytes
            ),
        )
        .await
    }
    .await;
    if audited.is_err() {
        store.discard(draft);
        return Err(ApiError::internal());
    }
    let page = store.commit(draft).map_err(|_| ApiError::internal())?;
    Ok(Json(page.summary_with_link(&pages::pages_base(&gateway))))
}

/// `POST /v1/user/pages/{id}/remember {remember}`: keeps the page with no expiry, or lets it
/// expire a day from now. Only the page's person.
pub(crate) async fn remember(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    Json(request): Json<RememberRequest>,
) -> Result<Json<Value>, ApiError> {
    let person = resolve_signed_in(&gateway, bearer(&headers)?).await?;
    let store = gateway.pages.clone().ok_or_else(ApiError::not_found)?;
    match store.get(&id) {
        Some(page) if page.person_id == person.id => {}
        _ => return Err(ApiError::not_found()),
    }
    let limits = page_limits(&gateway).await?;
    let action = if request.remember {
        "moneypenny.page.remembered"
    } else {
        "moneypenny.page.forgotten"
    };
    audit(
        &gateway,
        &person,
        action,
        String::new(),
        Some(RESOURCE.to_owned()),
        &id,
    )
    .await
    .map_err(|_| ApiError::internal())?;
    let page = store
        .remember(&id, request.remember, limits.default_ttl.0)
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(page.summary_with_link(&pages::pages_base(&gateway))))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SharesRequest {
    subjects: Vec<String>,
}

/// A refusal with its reason, `{"error": reason}`.
fn refusal(status: StatusCode, reason: impl Into<String>) -> Response {
    (status, Json(json!({"error": reason.into()}))).into_response()
}

/// `PUT /v1/user/pages/{id}/shares {subjects}`: whom the page is shared with, in place of whom
/// it was; an empty list shares it with nobody. Only the page's person, and only while
/// `[assistant.pages] sharing` is on; a compartment only if they are read into it, an Operation
/// only where they hold `mission.read`. A viewer no share names any longer is refused at their
/// next request. Answers the page as its person lists it.
pub(crate) async fn share(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    Json(request): Json<SharesRequest>,
) -> Result<Response, ApiError> {
    let person = resolve_signed_in(&gateway, bearer(&headers)?).await?;
    let store = gateway.pages.clone().ok_or_else(ApiError::not_found)?;
    match store.get(&id) {
        Some(page) if page.person_id == person.id => {}
        _ => return Err(ApiError::not_found()),
    }
    let limits = page_limits(&gateway).await?;
    if !limits.sharing {
        return Ok(refusal(
            StatusCode::FORBIDDEN,
            "this deployment turns sharing pages off",
        ));
    }
    let mut subjects: Vec<String> = Vec::new();
    for subject in request.subjects {
        let subject = subject.trim().to_owned();
        if !subjects.contains(&subject) {
            subjects.push(subject);
        }
    }
    if !limits.max_shares.allows(subjects.len()) {
        return Ok(refusal(
            StatusCode::BAD_REQUEST,
            format!(
                "a page is shared with at most {} subjects",
                limits.max_shares
            ),
        ));
    }
    for subject in &subjects {
        match pages::share_subject(subject) {
            None => {
                return Ok(refusal(
                    StatusCode::BAD_REQUEST,
                    format!(
                        "{subject:?} is not person:, group:, account:, compartment: or \
                         operation: and an ID"
                    ),
                ));
            }
            Some(("compartment", compartment))
                if !pages::read_into(&gateway, &person, compartment).await =>
            {
                return Ok(refusal(
                    StatusCode::FORBIDDEN,
                    format!("you are not read into compartment {compartment}"),
                ));
            }
            Some(("operation", operation))
                if !pages::reads_operation(&gateway, &person, operation).await =>
            {
                return Ok(refusal(
                    StatusCode::FORBIDDEN,
                    format!("you do not hold mission.read in Operation {operation}"),
                ));
            }
            Some(_) => {}
        }
    }
    let target = if subjects.is_empty() {
        format!("{id} nobody")
    } else {
        format!("{id} {}", subjects.join(" "))
    };
    audit(
        &gateway,
        &person,
        "moneypenny.page.shared",
        String::new(),
        Some(RESOURCE.to_owned()),
        &target,
    )
    .await
    .map_err(|_| ApiError::internal())?;
    let page = store
        .share(&id, subjects)
        .map_err(|_| ApiError::internal())?
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(page.summary_with_link(&pages::pages_base(&gateway))).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PublicRequest {
    on: bool,
}

/// `PUT /v1/user/pages/{id}/public {on}`: gives the page a public link, `{pages
/// base}/s/{token}/`, which opens it for anyone holding the link with no sign-in and no feeds,
/// until the person turns it off or the page goes; turning it on again keeps the same link.
/// Only the page's person, and only while `[assistant.pages] public` is on; turning it off is
/// always allowed. Audited as `moneypenny.page.public`. Answers the page as its person lists
/// it, with `public_url`.
pub(crate) async fn public(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    Json(request): Json<PublicRequest>,
) -> Result<Response, ApiError> {
    let person = resolve_signed_in(&gateway, bearer(&headers)?).await?;
    let store = gateway.pages.clone().ok_or_else(ApiError::not_found)?;
    match store.get(&id) {
        Some(page) if page.person_id == person.id => {}
        _ => return Err(ApiError::not_found()),
    }
    let limits = page_limits(&gateway).await?;
    if request.on && !limits.public {
        return Ok(refusal(
            StatusCode::FORBIDDEN,
            "this deployment turns public links off",
        ));
    }
    audit(
        &gateway,
        &person,
        "moneypenny.page.public",
        String::new(),
        Some(RESOURCE.to_owned()),
        &format!("{id} {}", if request.on { "on" } else { "off" }),
    )
    .await
    .map_err(|_| ApiError::internal())?;
    let page = store
        .set_public(&id, request.on)
        .map_err(|_| ApiError::internal())?
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(page.summary_with_link(&pages::pages_base(&gateway))).into_response())
}

/// `DELETE /v1/user/pages/{id}`: deletes the page. Only the page's person.
pub(crate) async fn delete(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
) -> Result<StatusCode, ApiError> {
    let person = resolve_signed_in(&gateway, bearer(&headers)?).await?;
    let store = gateway.pages.clone().ok_or_else(ApiError::not_found)?;
    match store.get(&id) {
        Some(page) if page.person_id == person.id => {}
        _ => return Err(ApiError::not_found()),
    }
    audit(
        &gateway,
        &person,
        "moneypenny.page.deleted",
        String::new(),
        Some(RESOURCE.to_owned()),
        &format!("{id} by the person"),
    )
    .await
    .map_err(|_| ApiError::internal())?;
    store.delete(&id);
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------------------
// The sweeper
// ---------------------------------------------------------------------------------------

/// Deletes the expired pages, expired links and stale uploads once, auditing each page as
/// `moneypenny.page.expired` by its person; answers how many pages went.
pub(crate) async fn sweep_once(gateway: &Gateway) -> usize {
    let Some(store) = gateway.pages.clone() else {
        return 0;
    };
    let stage = assistant_settings(gateway).await.map_or_else(
        |_| ai6::AssistantPageLimits::default().stage_ttl.0,
        |settings| settings.pages().stage_ttl.0,
    );
    let gone = store.sweep(now(), stage);
    // An image goes when her conversation log forgets the message that named it.
    if let (Some(images), Some(age)) = (
        &gateway.images,
        super::gateway_limits(gateway).log_age.get(),
    ) {
        let images = images.clone();
        let _ = tokio::task::spawn_blocking(move || images.sweep(age)).await;
    }
    for page in &gone {
        let person = ai6::Person {
            id: page.person_id.clone(),
            name: page.person_id.clone(),
            ..ai6::Person::default()
        };
        let _ = audit(
            gateway,
            &person,
            "moneypenny.page.expired",
            String::new(),
            Some(RESOURCE.to_owned()),
            &page.id,
        )
        .await;
    }
    gone.len()
}

/// Sweeps every `[assistant.pages] sweep_every`, for as long as the gateway lives.
pub(crate) async fn sweeper(gateway: Gateway) {
    loop {
        let every = assistant_settings(&gateway).await.map_or_else(
            |_| ai6::AssistantPageLimits::default().sweep_every.0,
            |settings| settings.pages().sweep_every.0,
        );
        tokio::time::sleep(every).await;
        sweep_once(&gateway).await;
    }
}
