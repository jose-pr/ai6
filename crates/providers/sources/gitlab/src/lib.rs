// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ai6-source-gitlab`: the `gitlab` provider. As a Source it lists the open issues of one
//! project that carry the configured labels; as a Tracker it reads, comments on, labels,
//! closes, links and creates issues of that project. Requests are blocking; the host calls
//! them off its async runtime.

#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

ai6::guatiao::providers!(Gitlab);

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use ai6::guatiao::library::ProviderError;
use ai6::guatiao::{FromValue, Provider, Schema, Status, ToValue};
use ai6::{
    IssueSpec, PostedComment, Reply, ReplyBatch, ReplyPoll, Source, SourceBatch, SourceFacts,
    SourceItem, SourcePoll, Tracker, TrackerCapabilities, TrackerIssue, TrackerLink, TrackerPost,
    TrackerUpdate, settled_cursor,
};
use serde::{Deserialize, Serialize};
use url::Url;

/// The provider ID an Operation names under `sources`.
pub const PROVIDER_ID: &str = "gitlab";

/// What marks a comment the provider posted, whoever the token turns out to be.
const MARKER_PREFIX: &str = "<!-- ai6:";

/// One instance's settings, from `[operation.<id>.sources.<name>]`.
///
/// The Station reads its own keys (`provider`, `intake`, `interval_secs`, the status maps and
/// what Agents may touch) and passes the rest here.
#[derive(Debug, Clone, ToValue, FromValue, Schema)]
#[map(crate = ::ai6::guatiao, deny_unknown_fields)]
pub struct Settings {
    /// `group/name`, or `group/subgroup/name`; a bare string under `sources` is this value.
    #[schema(title = "Project")]
    #[map(default)]
    project: String,
    /// Another spelling of `project`, which a bare string under `sources` is; set at most one.
    #[schema(title = "Target")]
    target: Option<String>,
    /// An issue needs every one of these labels to become a Mission.
    #[schema(title = "Intake labels")]
    #[map(default = vec!["ai6:ready".to_owned()])]
    labels: Vec<String>,
    /// Only issues assigned to this username, when set.
    #[schema(title = "Assignee")]
    assignee: Option<String>,
    /// The environment variable holding the token; the token itself is never configured.
    #[schema(
        title = "Token variable",
        format = "credential-variable:GITLAB_TOKEN,GITLAB_ACCESS_TOKEN"
    )]
    #[map(default = "GITLAB_TOKEN".to_owned())]
    token_env: String,
    /// The REST API root; `https`, or `http` on a loopback address.
    #[schema(title = "API address")]
    #[map(default = "https://gitlab.com/api/v4".to_owned())]
    api_url: String,
    /// A PEM file of certificate authorities to trust besides the public roots, by absolute path.
    /// A set one is reported as a weakening: more authorities can vouch for this service.
    #[schema(title = "Certificate authorities")]
    ca_file: Option<PathBuf>,
    /// Seconds one request may take. 0 is refused.
    #[schema(title = "A request may take", format = "seconds")]
    #[map(default = 30)]
    request_timeout_secs: u64,
    /// Issues, comments or labels asked for per page. 0 is refused.
    #[schema(title = "Items per page")]
    #[map(default = 100)]
    page_size: u32,
    /// Pages one listing reads at most. 0 is refused.
    #[schema(title = "Pages per listing")]
    #[map(default = 5)]
    max_pages: u64,
    /// Seconds a poll searches behind the cursor, for an issue the listing showed after a newer
    /// one, or labelled within a minute of its last change, which GitLab leaves out of its
    /// `updated_at`. 0 searches from the cursor.
    #[schema(title = "Search behind the cursor by", format = "seconds")]
    #[map(default = 120)]
    settling_secs: u64,
    /// GitLab usernames besides the issue's author and the project members below whose comments
    /// may answer a question.
    #[schema(title = "People who may answer")]
    #[map(default)]
    reply_authors: Vec<String>,
    /// The least project access level whose comments may answer a question: 10 Guest,
    /// 15 Planner, 20 Reporter, 30 Developer, 40 Maintainer, 50 Owner.
    #[schema(title = "Least access that may answer")]
    #[map(default = 30)]
    reply_min_access: u64,
    /// How long, in seconds, the project's labels and settings are remembered.
    #[schema(title = "Remember the project for", format = "seconds")]
    #[map(default = 600)]
    capability_ttl_secs: u64,
    /// The page people read the issues on as a board; the project's issue boards when unset.
    /// `https`.
    #[schema(title = "Board address")]
    board_url: Option<String>,
}

/// GitLab issues as an AI6 Source and Tracker.
#[derive(Debug, Provider)]
#[provider(
    Source,
    Tracker,
    id = "gitlab",
    name = "GitLab issues",
    config = Settings,
    crate = ::ai6::guatiao
)]
pub struct Gitlab {
    settings: Settings,
    api: Url,
    agent: ureq::Agent,
    /// The project-level capabilities and when they were read.
    capabilities: Mutex<Option<(Instant, TrackerCapabilities)>>,
}

impl Gitlab {
    /// Builds the provider from the instance's settings.
    ///
    /// # Errors
    ///
    /// Returns a message for an unknown key, a malformed project path, a limit of 0 or an
    /// insecure API address.
    pub fn new(mut settings: Settings) -> Result<Self, String> {
        if let Some(target) = settings.target.take() {
            if !settings.project.is_empty() {
                return Err("set `project` or `target`, not both".to_owned());
            }
            settings.project = target;
        }
        let valid_part = |part: &str| {
            !part.is_empty()
                && !part.starts_with('.')
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        };
        let parts: Vec<&str> = settings.project.split('/').collect();
        if parts.len() < 2 || !parts.iter().all(|part| valid_part(part)) {
            return Err("project must be `group/name` or `group/subgroup/name`".to_owned());
        }
        if settings.token_env.trim().is_empty() {
            return Err("token_env must name an environment variable".to_owned());
        }
        let api = Url::parse(settings.api_url.trim_end_matches('/'))
            .map_err(|e| format!("api_url: {e}"))?;
        let loopback = matches!(api.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        if api.scheme() != "https" && !(api.scheme() == "http" && loopback) {
            return Err("api_url must be https (http only on a loopback address)".to_owned());
        }
        if let Some(board) = &settings.board_url {
            https_page(board).map_err(|e| format!("board_url: {e}"))?;
        }
        for (name, zero) in [
            ("request_timeout_secs", settings.request_timeout_secs == 0),
            ("page_size", settings.page_size == 0),
            ("max_pages", settings.max_pages == 0),
        ] {
            if zero {
                return Err(format!("{name} must be at least 1"));
            }
        }
        let mut agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(settings.request_timeout_secs)))
            .max_redirects(0)
            .http_status_as_error(false);
        if let Some(ca_file) = &settings.ca_file {
            agent = agent.tls_config(ai6::tls::trusting_file(ca_file)?);
        }
        let agent = agent.build().into();
        Ok(Self {
            settings,
            api,
            agent,
            capabilities: Mutex::new(None),
        })
    }

    fn endpoint(&self, path: &str) -> String {
        format!("{}{path}", self.api.as_str().trim_end_matches('/'))
    }

    /// GraphQL beside the REST root: `.../api/v4` answers GraphQL at `.../api/graphql`.
    fn graphql_url(&self) -> String {
        let mut api = self.api.clone();
        if !api.path().ends_with('/') {
            api.set_path(&format!("{}/", api.path()));
        }
        api.join("../graphql")
            .map_or_else(|_| self.endpoint("/graphql"), |url| url.to_string())
    }

    /// The web address of the project, for links GitLab's answers do not carry: the API root
    /// less its `/api/v4`.
    fn web_project(&self) -> Option<String> {
        let api = self.api.as_str().trim_end_matches('/');
        api.strip_suffix("/api/v4")
            .map(|web| format!("{web}/{}", self.settings.project))
    }

    fn token(&self) -> Option<String> {
        std::env::var(&self.settings.token_env)
            .ok()
            .filter(|token| !token.trim().is_empty())
    }

    /// One request, answered with whatever status GitLab gave. Reads go without a token when
    /// none is set (public projects); any other method needs one.
    fn send<B: Serialize + ?Sized>(
        &self,
        method: &str,
        url: &str,
        query: &[(&str, String)],
        body: Option<&B>,
    ) -> Result<ureq::http::Response<ureq::Body>, ProviderError> {
        let mut url = Url::parse(url).map_err(|e| failure(&format!("bad address: {e}")))?;
        for (key, value) in query {
            url.query_pairs_mut().append_pair(key, value);
        }
        let mut request = ureq::http::Request::builder()
            .method(method)
            .uri(url.as_str())
            .header("Accept", "application/json")
            .header("User-Agent", "ai6-source-gitlab");
        match self.token() {
            Some(token) => request = request.header("PRIVATE-TOKEN", token),
            None if method != "GET" => {
                return Err(failure(&format!(
                    "no token: set the environment variable {}",
                    self.settings.token_env
                )));
            }
            None => {}
        }
        let bytes = match body {
            Some(body) => {
                request = request.header("Content-Type", "application/json");
                serde_json::to_vec(body).map_err(|e| failure(&e.to_string()))?
            }
            None => Vec::new(),
        };
        let request = request
            .body(bytes)
            .map_err(|e| failure(&format!("bad request: {e}")))?;
        self.agent
            .run(request)
            .map_err(|e| failure(&format!("request failed: {e}")))
    }

    /// One request whose status must be a success.
    fn call<B: Serialize + ?Sized>(
        &self,
        method: &str,
        url: &str,
        query: &[(&str, String)],
        body: Option<&B>,
    ) -> Result<ureq::http::Response<ureq::Body>, ProviderError> {
        let response = self.send(method, url, query, body)?;
        self.check(&response)?;
        Ok(response)
    }

    fn get(
        &self,
        url: &str,
        query: &[(&str, String)],
    ) -> Result<ureq::http::Response<ureq::Body>, ProviderError> {
        self.call("GET", url, query, None::<&()>)
    }

    fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: &str,
        query: &[(&str, String)],
    ) -> Result<T, ProviderError> {
        read_json(self.get(url, query)?)
    }

    fn check(&self, response: &ureq::http::Response<ureq::Body>) -> Result<(), ProviderError> {
        let status = response.status().as_u16();
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
        };
        match status {
            200..=299 => Ok(()),
            429 => Err(failure(&format!(
                "GitLab rate limit reached; retry after {}s",
                header("retry-after").unwrap_or("60")
            ))),
            401 => Err(failure(&format!(
                "GitLab refused the token in {}",
                self.settings.token_env
            ))),
            403 => Err(failure(&format!(
                "GitLab does not let the token in {} do this",
                self.settings.token_env
            ))),
            // A private project answers 404, not 401, to a request with no token.
            404 if self.token().is_none() => Err(failure(&format!(
                "GitLab does not show this project or issue without a token: \
                 set the environment variable {}",
                self.settings.token_env
            ))),
            404 => Err(failure(
                "GitLab does not show this project or issue to the token",
            )),
            400 | 422 => Err(failure("GitLab rejected the request as invalid")),
            other => Err(failure(&format!("GitLab answered status {other}"))),
        }
    }

    fn project_url(&self) -> String {
        self.endpoint(&format!(
            "/projects/{}",
            encode_segment(&self.settings.project)
        ))
    }

    fn issues_url(&self) -> String {
        format!("{}/issues", self.project_url())
    }

    /// The issue's project-local number (`iid`) of `item`, which must name this instance's
    /// project.
    fn iid(&self, item: &str) -> Result<u64, ProviderError> {
        let (project, iid) = item
            .rsplit_once('#')
            .ok_or_else(|| bad_value(&format!("{item:?} is not an issue ID like group/name#1")))?;
        let iid = iid
            .parse::<u64>()
            .map_err(|_| bad_value(&format!("{item:?} has no issue number")))?;
        if !project.eq_ignore_ascii_case(&self.settings.project) {
            return Err(bad_value(&format!(
                "foreign item {item:?}: this instance serves {}",
                self.settings.project
            )));
        }
        Ok(iid)
    }

    fn issue_url(&self, iid: u64) -> String {
        format!("{}/{iid}", self.issues_url())
    }

    fn item_id(&self, iid: u64) -> String {
        format!("{}#{iid}", self.settings.project)
    }

    /// Reads every page of a listing from `url`, up to `max_pages`, following `Link:
    /// rel="next"` on the API origin. Also says whether more pages remained.
    fn pages<T: serde::de::DeserializeOwned>(
        &self,
        url: &str,
        query: &[(&str, String)],
        mut keep_going: impl FnMut(&[T]) -> bool,
    ) -> Result<(Vec<T>, bool), ProviderError> {
        let mut url = url.to_owned();
        let mut first = true;
        let mut items = Vec::new();
        let mut more = false;
        for _ in 0..self.settings.max_pages {
            let response = self.get(&url, if first { query } else { &[] })?;
            first = false;
            let next = next_link(response.headers().get("link").and_then(|v| v.to_str().ok()))
                .filter(|next| same_origin(next, &self.api));
            let exhausted = response
                .headers()
                .get("ratelimit-remaining")
                .and_then(|value| value.to_str().ok())
                == Some("0");
            let page: Vec<T> = read_json(response)?;
            let go_on = keep_going(&page);
            items.extend(page);
            more = next.is_some();
            match next {
                Some(next) if go_on && !exhausted => url = next,
                _ => break,
            }
        }
        Ok((items, more))
    }

    /// Whether the credential may write: a personal, project or group access token names its
    /// scopes, and only `api` writes. A credential that answers no scopes (an OAuth token, a
    /// job token) does not say, so it is taken to write.
    fn token_writes(&self) -> bool {
        let Ok(token) =
            self.get_json::<TokenSelfDto>(&self.endpoint("/personal_access_tokens/self"), &[])
        else {
            return true;
        };
        token
            .scopes
            .is_none_or(|scopes| scopes.iter().any(|scope| scope == "api"))
    }

    fn project_capabilities(&self) -> Result<TrackerCapabilities, ProviderError> {
        let ttl = Duration::from_secs(self.settings.capability_ttl_secs);
        if let Ok(cache) = self.capabilities.lock()
            && let Some((at, capabilities)) = cache.as_ref()
            && at.elapsed() < ttl
        {
            return Ok(capabilities.clone());
        }
        let project: ProjectDto = self.get_json(&self.project_url(), &[])?;
        // `internal` is every signed-in user of the instance: neither of the two answers.
        let visibility = match project.visibility.as_deref() {
            Some("private") => "private",
            Some("public") => "public",
            _ => "unknown",
        };
        let (labels, _) = self.pages::<LabelDto>(
            &format!("{}/labels", self.project_url()),
            &[("per_page", self.settings.page_size.to_string())],
            |_| true,
        )?;
        let labels = labels.into_iter().map(|label| label.name).collect();
        let issues_enabled = project.issues_enabled.unwrap_or(true)
            && project.issues_access_level.as_deref() != Some("disabled");
        let writes = self.token_writes();
        let capabilities = TrackerCapabilities {
            comment: writes,
            edit_comment: writes,
            labels,
            free_labels: false,
            transitions: Vec::new(),
            assign: writes,
            close: writes,
            create: issues_enabled && writes,
            issue_types: Vec::new(),
            priorities: Vec::new(),
            children: "subtasks".to_owned(),
            links: vec!["issue_links".to_owned()],
            replies: true,
            visibility: visibility.to_owned(),
            markers: true,
        };
        if let Ok(mut cache) = self.capabilities.lock() {
            *cache = Some((Instant::now(), capabilities.clone()));
        }
        Ok(capabilities)
    }

    /// One GraphQL request; GitLab answers errors inside a 200, so those fail too.
    fn graphql<V: Serialize, D: serde::de::DeserializeOwned>(
        &self,
        query: &str,
        variables: V,
    ) -> Result<Option<D>, ProviderError> {
        let answer: GraphqlResponse<D> = read_json(self.call(
            "POST",
            &self.graphql_url(),
            &[],
            Some(&GraphqlRequest { query, variables }),
        )?)?;
        if answer.errors.is_some_and(|errors| !errors.is_empty()) {
            return Err(failure("GitLab refused the GraphQL request"));
        }
        Ok(answer.data)
    }

    /// The parent of a task, which only GraphQL tells: `group/name#iid`.
    fn parent_of(&self, iid: u64) -> Option<String> {
        let answer: ParentQueryData = self
            .graphql(
                "query($path: ID!, $iid: String!) { project(fullPath: $path) { \
                 workItems(iid: $iid) { nodes { widgets { \
                 ... on WorkItemWidgetHierarchy { parent { iid namespace { fullPath } } } } } } } }",
                ParentQueryVariables {
                    path: &self.settings.project,
                    iid: iid.to_string(),
                },
            )
            .ok()??;
        let nodes = answer.project?.work_items?.nodes?;
        let widgets = nodes.into_iter().next()?.widgets?;
        widgets.into_iter().find_map(|widget| {
            let parent = widget.parent?;
            let iid = parent.iid?;
            let path = parent
                .namespace
                .and_then(|ns| ns.full_path)
                .unwrap_or_else(|| self.settings.project.clone());
            Some(format!("{path}#{iid}"))
        })
    }

    /// Makes the task `child` (a global issue ID) a child of `parent` (another).
    fn attach(&self, child: u64, parent: u64) -> Result<(), ProviderError> {
        let answer: Option<AttachData> = self.graphql(
            "mutation($id: WorkItemID!, $parent: WorkItemID!) { workItemUpdate(input: \
             {id: $id, hierarchyWidget: {parentId: $parent}}) { errors } }",
            AttachVariables {
                id: format!("gid://gitlab/WorkItem/{child}"),
                parent: format!("gid://gitlab/WorkItem/{parent}"),
            },
        )?;
        let refused = answer
            .and_then(|data| data.work_item_update)
            .and_then(|update| update.errors)
            .is_none_or(|errors| !errors.is_empty());
        if refused {
            return Err(failure("GitLab refused to attach the child"));
        }
        Ok(())
    }

    /// The user ID of a project member by username, for assigning.
    fn member_id(&self, username: &str) -> Result<u64, ProviderError> {
        let members: Vec<MemberDto> = self.get_json(
            &format!("{}/members/all", self.project_url()),
            &[("query", username.to_owned())],
        )?;
        members
            .into_iter()
            .find(|member| member.username.eq_ignore_ascii_case(username))
            .map(|member| member.id)
            .ok_or_else(|| bad_value(&format!("GitLab has no member {username} in this project")))
    }

    /// The access level of a user in the project, 0 when not a member.
    fn access_of(&self, user_id: u64) -> u64 {
        let response = self.send(
            "GET",
            &format!("{}/members/all/{user_id}", self.project_url()),
            &[],
            None::<&()>,
        );
        match response {
            Ok(response) if response.status().is_success() => {
                read_json::<MemberAccessDto>(response)
                    .ok()
                    .and_then(|member| member.access_level)
                    .unwrap_or(0)
            }
            _ => 0,
        }
    }

    fn unsupported(what: &str, can: &str) -> ProviderError {
        ProviderError::new(
            Status::GUATIAO_ERR_UNSUPPORTED,
            &format!("GitLab cannot {what}; it can {can}"),
        )
    }
}

impl TryFrom<Settings> for Gitlab {
    type Error = ProviderError;

    fn try_from(settings: Settings) -> Result<Self, Self::Error> {
        Self::new(settings).map_err(|e| ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, &e))
    }
}

impl Gitlab {
    /// The issues changed since `since`, oldest change first, and whether more remain past the
    /// pages one poll reads.
    fn changed_issues(
        &self,
        since: Option<&str>,
    ) -> Result<(Vec<SourceItem>, bool), ProviderError> {
        let mut query = vec![
            ("state", "opened".to_owned()),
            ("order_by", "updated_at".to_owned()),
            ("sort", "asc".to_owned()),
            ("per_page", self.settings.page_size.to_string()),
        ];
        if !self.settings.labels.is_empty() {
            query.push(("labels", self.settings.labels.join(",")));
        }
        if let Some(assignee) = &self.settings.assignee {
            query.push(("assignee_username", assignee.clone()));
        }
        if let Some(since) = since {
            query.push(("updated_after", since.to_owned()));
        }
        let (issues, more) = self.pages::<IssueDto>(&self.issues_url(), &query, |_| true)?;
        let items = issues
            .into_iter()
            .map(|issue| item_of(&self.settings.project, issue))
            .collect();
        Ok((items, more))
    }
}

impl Gitlab {
    /// The text of one file of the project at its default branch, `None` when it has none
    /// there.
    fn repository_file(&self, path: &str) -> Result<Option<String>, ProviderError> {
        let url = format!(
            "{}/repository/files/{}/raw",
            self.project_url(),
            encode_segment(path)
        );
        let response = self.send("GET", &url, &[("ref", "HEAD".to_owned())], None::<&()>)?;
        if response.status().as_u16() == 404 {
            return Ok(None);
        }
        self.check(&response)?;
        response
            .into_body()
            .read_to_string()
            .map(Some)
            .map_err(|e| failure(&format!("could not read {path}: {e}")))
    }

    /// The Markdown files directly under `directory`, by path; none when it does not exist.
    fn markdown_files(&self, directory: &str) -> Result<Vec<String>, ProviderError> {
        let url = format!("{}/repository/tree", self.project_url());
        let mut files = Vec::new();
        for page in 1_u32.. {
            let query = [
                ("path", directory.to_owned()),
                ("per_page", "100".to_owned()),
                ("page", page.to_string()),
            ];
            let response = self.send("GET", &url, &query, None::<&()>)?;
            if response.status().as_u16() == 404 {
                break;
            }
            self.check(&response)?;
            let entries: Vec<TreeEntryDto> = read_json(response)?;
            let count = entries.len();
            files.extend(entries.into_iter().filter_map(|entry| {
                (entry.kind == "blob" && entry.path.to_ascii_lowercase().ends_with(".md"))
                    .then_some(entry.path)
            }));
            if count < 100 {
                break;
            }
        }
        Ok(files)
    }
}

impl Source for Gitlab {
    fn issue_templates(&self) -> Result<Vec<String>, ProviderError> {
        let mut templates = Vec::new();
        for path in self.markdown_files(".gitlab/issue_templates")? {
            templates.extend(self.repository_file(&path)?);
        }
        Ok(templates)
    }

    fn poll(&self, request: SourcePoll) -> Result<SourceBatch, ProviderError> {
        let since = request.cursor.as_deref().map(|cursor| {
            settled_cursor(cursor, self.settings.settling_secs).unwrap_or_else(|| cursor.to_owned())
        });
        let (mut items, more) = self.changed_issues(since.as_deref())?;
        // Pages filled by what the margin repeats would keep every poll from what follows them.
        if more
            && since != request.cursor
            && !items
                .iter()
                .any(|item| Some(item.updated.as_str()) > request.cursor.as_deref())
        {
            items = self.changed_issues(request.cursor.as_deref())?.0;
        }
        // What the margin repeats is older than the cursor, which never moves back for it.
        let cursor = items
            .iter()
            .map(|item| item.updated.clone())
            .chain(request.cursor)
            .max();
        Ok(SourceBatch { items, cursor })
    }

    fn board_url(&self) -> Result<Option<String>, ProviderError> {
        Ok(self.settings.board_url.clone().or_else(|| {
            self.web_project()
                .filter(|web| web.starts_with("https://"))
                .map(|web| format!("{web}/-/boards"))
        }))
    }

    fn facts(&self) -> Result<SourceFacts, ProviderError> {
        let mut credential_variables = vec![self.settings.token_env.clone()];
        credential_variables.extend(CLI_TOKEN_VARIABLES.map(str::to_owned));
        credential_variables.sort();
        credential_variables.dedup();
        Ok(SourceFacts {
            web: self.web_project().filter(|web| web.starts_with("https://")),
            project: None,
            intake_labels: self.settings.labels.clone(),
            hosts: self
                .api
                .host_str()
                .map(str::to_lowercase)
                .into_iter()
                .collect(),
            credential_variables,
        })
    }
}

/// The variables GitLab's command line tool reads its token from, beside the one configured.
const CLI_TOKEN_VARIABLES: [&str; 2] = ["GITLAB_TOKEN", "GITLAB_ACCESS_TOKEN"];

impl Tracker for Gitlab {
    fn capabilities(&self, item: Option<String>) -> Result<TrackerCapabilities, ProviderError> {
        let mut capabilities = self.project_capabilities()?;
        if let Some(item) = item {
            let iid = self.iid(&item)?;
            // A task takes no children; an issue that cannot be read takes none either.
            let kind = self
                .get_json::<IssueTypeDto>(&self.issue_url(iid), &[])
                .ok()
                .and_then(|issue| issue.issue_type);
            if kind.as_deref() != Some("issue") {
                capabilities.children = "none".to_owned();
            }
        }
        Ok(capabilities)
    }

    fn issue(&self, item: String) -> Result<TrackerIssue, ProviderError> {
        let iid = self.iid(&item)?;
        let issue: IssueDto = self.get_json(&self.issue_url(iid), &[])?;
        let is_task = issue.issue_type.as_deref() == Some("task");
        let mut read = issue_of(&self.settings.project, issue);
        if is_task {
            read.parent = self.parent_of(iid);
        }
        Ok(read)
    }

    fn replies(&self, request: ReplyPoll) -> Result<ReplyBatch, ProviderError> {
        let wanted: Vec<u64> = request
            .items
            .iter()
            .map(|item| self.iid(item))
            .collect::<Result<_, _>>()?;
        let mut cursor = request.since.clone();
        let mut replies = Vec::new();
        let mut access: BTreeMap<u64, u64> = BTreeMap::new();
        let since = request.since.as_deref();
        for iid in wanted {
            // Newest first, so a page that reaches the cursor is the last one read.
            let (notes, _) = self.pages::<NoteDto>(
                &format!("{}/notes", self.issue_url(iid)),
                &[
                    ("order_by", "updated_at".to_owned()),
                    ("sort", "desc".to_owned()),
                    ("per_page", self.settings.page_size.to_string()),
                ],
                |page| {
                    page.iter().all(|note| {
                        since.is_none_or(|since| {
                            note.updated_at
                                .as_deref()
                                .is_some_and(|updated| updated >= since)
                        })
                    })
                },
            )?;
            let mut author: Option<Option<String>> = None;
            for note in notes.into_iter().rev() {
                let Some(updated) = note.updated_at.as_deref() else {
                    continue;
                };
                if since.is_some_and(|since| updated < since) {
                    continue;
                }
                if cursor.as_deref().is_none_or(|current| updated > current) {
                    cursor = Some(updated.to_owned());
                }
                // Label, assignee and state changes are notes too, written by GitLab.
                if note.system == Some(true) {
                    continue;
                }
                let username = note
                    .author
                    .as_ref()
                    .and_then(|author| author.username.as_deref())
                    .unwrap_or_default()
                    .to_owned();
                let user_id = note.author.as_ref().and_then(|author| author.id);
                let permitted = self
                    .settings
                    .reply_authors
                    .iter()
                    .any(|allowed| allowed.eq_ignore_ascii_case(&username))
                    || author
                        .get_or_insert_with(|| {
                            self.get_json::<IssueAuthorDto>(&self.issue_url(iid), &[])
                                .ok()
                                .and_then(|issue| issue.author?.username)
                        })
                        .as_deref()
                        .is_some_and(|author| author.eq_ignore_ascii_case(&username))
                    || user_id.is_some_and(|id| {
                        *access.entry(id).or_insert_with(|| self.access_of(id))
                            >= self.settings.reply_min_access
                    });
                let body = note.body.unwrap_or_default();
                replies.push(Reply {
                    id: note.id.to_string(),
                    item: self.item_id(iid),
                    author_id: username.clone(),
                    author: username,
                    permitted,
                    // By the marker alone: the token may be a person's, whose replies count.
                    own: body.contains(MARKER_PREFIX),
                    body,
                    created: note.created_at.unwrap_or_default(),
                });
            }
        }
        Ok(ReplyBatch { replies, cursor })
    }

    fn post(&self, post: TrackerPost) -> Result<PostedComment, ProviderError> {
        let iid = self.iid(&post.item)?;
        if post.body.trim().is_empty() {
            return Err(bad_value(
                "the comment is empty, and GitLab refuses such a comment",
            ));
        }
        let mut body = post.body;
        let marker: String = post
            .marker
            .as_deref()
            .unwrap_or("comment")
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
            .collect();
        body.push_str(&format!("\n\n{MARKER_PREFIX}{marker} -->"));
        let payload = NoteBodyRequest { body: &body };
        let notes = format!("{}/notes", self.issue_url(iid));
        let note: PostedNoteDto = match &post.edit {
            Some(id) => {
                if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(bad_value("a comment ID is a number"));
                }
                read_json(self.call("PUT", &format!("{notes}/{id}"), &[], Some(&payload))?)?
            }
            None => read_json(self.call("POST", &notes, &[], Some(&payload))?)?,
        };
        let id = note.id;
        Ok(PostedComment {
            id: id.to_string(),
            url: self
                .web_project()
                .map(|web| format!("{web}/-/issues/{iid}#note_{id}")),
        })
    }

    fn update(&self, update: TrackerUpdate) -> Result<(), ProviderError> {
        let iid = self.iid(&update.item)?;
        if update.transition.is_some() {
            return Err(Self::unsupported(
                "make a workflow transition",
                "set the state to open or closed",
            ));
        }
        let state_event = match update.state.as_deref() {
            None => None,
            Some("closed") => Some("close"),
            Some("open") => Some("reopen"),
            Some(other) => {
                return Err(bad_value(&format!(
                    "state {other:?} is not `open` or `closed`"
                )));
            }
        };
        let mut changes = UpdateIssueRequest::default();
        // GitLab takes labels as one comma-separated list, and ignores one the issue lacks.
        if !update.add_labels.is_empty() {
            changes.add_labels = Some(update.add_labels.join(","));
        }
        if !update.remove_labels.is_empty() {
            changes.remove_labels = Some(update.remove_labels.join(","));
        }
        changes.state_event = state_event;
        if !update.add_assignees.is_empty() || !update.remove_assignees.is_empty() {
            // GitLab replaces the whole list, so the change starts from the issue's own.
            let issue: IssueAssigneesDto = self.get_json(&self.issue_url(iid), &[])?;
            let mut assignees: Vec<(u64, String)> = issue
                .assignees
                .into_iter()
                .flatten()
                .filter_map(|person| Some((person.id?, person.username?)))
                .collect();
            assignees.retain(|(_, name)| {
                !update
                    .remove_assignees
                    .iter()
                    .any(|gone| gone.eq_ignore_ascii_case(name))
            });
            for name in &update.add_assignees {
                if !assignees
                    .iter()
                    .any(|(_, have)| have.eq_ignore_ascii_case(name))
                {
                    assignees.push((self.member_id(name)?, name.clone()));
                }
            }
            changes.assignee_ids = Some(assignees.into_iter().map(|(id, _)| id).collect());
        }
        if changes.is_empty() {
            return Ok(());
        }
        self.call("PUT", &self.issue_url(iid), &[], Some(&changes))?;
        Ok(())
    }

    fn create(&self, spec: IssueSpec) -> Result<TrackerIssue, ProviderError> {
        let capabilities = self.project_capabilities()?;
        if !capabilities.create {
            return Err(Self::unsupported(
                "create issues here",
                "read and comment on them",
            ));
        }
        // Only an issue takes children, and a child is a task under it.
        let parent = match spec.parent.as_deref() {
            Some(parent) => {
                let iid = self.iid(parent)?;
                self.get_json::<IssueParentDto>(&self.issue_url(iid), &[])
                    .ok()
                    .filter(|issue| issue.issue_type.as_deref() == Some("issue"))
                    .and_then(|issue| Some((iid, issue.id?)))
            }
            None => None,
        };
        // A label the project lacks would be created by GitLab: keep the ones it has.
        let labels: Vec<&str> = spec
            .labels
            .iter()
            .filter(|label| capabilities.labels.contains(label))
            .map(String::as_str)
            .collect();
        let payload = CreateIssueRequest {
            title: &spec.title,
            description: &spec.body,
            labels: labels.join(","),
            issue_type: parent.map(|_| "task"),
        };
        let created: IssueDto =
            read_json(self.call("POST", &self.issues_url(), &[], Some(&payload))?)?;
        let created_id = created.id;
        let mut issue = issue_of(&self.settings.project, created);
        if let (Some((parent_iid, parent_id)), Some(id)) = (parent, created_id) {
            // The task exists either way; the caller names its parent in text when unattached.
            if self.attach(id, parent_id).is_ok() {
                issue.parent = Some(self.item_id(parent_iid));
            }
        }
        Ok(issue)
    }

    fn link(&self, link: TrackerLink) -> Result<(), ProviderError> {
        let from = self.iid(&link.from)?;
        let Some(to) = link.to.as_deref() else {
            if link.url.is_some() {
                return Err(Self::unsupported(
                    "link an issue to an address",
                    "link two issues, or name the address in a comment",
                ));
            }
            return Err(bad_value("a link names an issue or an address"));
        };
        let to = self.iid(to)?;
        let response = self.send(
            "POST",
            &format!("{}/links", self.issue_url(from)),
            &[],
            Some(&LinkIssueRequest {
                target_project_id: &self.settings.project,
                target_issue_iid: to.to_string(),
                link_type: "relates_to",
            }),
        )?;
        // Two issues already linked answer 409: the state asked for.
        if response.status().as_u16() == 409 {
            return Ok(());
        }
        self.check(&response)
    }
}

#[derive(Deserialize)]
struct TokenSelfDto {
    scopes: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct ProjectDto {
    visibility: Option<String>,
    issues_enabled: Option<bool>,
    issues_access_level: Option<String>,
}

#[derive(Deserialize)]
struct LabelDto {
    name: String,
}

#[derive(Deserialize)]
struct MemberDto {
    id: u64,
    username: String,
}

#[derive(Deserialize)]
struct MemberAccessDto {
    access_level: Option<u64>,
}

#[derive(Deserialize)]
struct TreeEntryDto {
    path: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct UserDto {
    id: Option<u64>,
    username: Option<String>,
}

#[derive(Deserialize)]
struct IssueDto {
    id: Option<u64>,
    iid: u64,
    title: String,
    description: Option<String>,
    state: Option<String>,
    web_url: Option<String>,
    labels: Option<Vec<String>>,
    assignees: Option<Vec<UserDto>>,
    author: Option<UserDto>,
    issue_type: Option<String>,
    updated_at: String,
}

#[derive(Deserialize)]
struct IssueTypeDto {
    issue_type: Option<String>,
}

#[derive(Deserialize)]
struct IssueAuthorDto {
    author: Option<UserDto>,
}

#[derive(Deserialize)]
struct IssueAssigneesDto {
    assignees: Option<Vec<UserDto>>,
}

#[derive(Deserialize)]
struct IssueParentDto {
    id: Option<u64>,
    issue_type: Option<String>,
}

#[derive(Deserialize)]
struct NoteDto {
    id: u64,
    body: Option<String>,
    system: Option<bool>,
    author: Option<UserDto>,
    created_at: Option<String>,
    updated_at: Option<String>,
}

#[derive(Deserialize)]
struct PostedNoteDto {
    id: u64,
}

#[derive(Serialize)]
struct NoteBodyRequest<'a> {
    body: &'a str,
}

#[derive(Default, Serialize)]
struct UpdateIssueRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    add_labels: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remove_labels: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    state_event: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    assignee_ids: Option<Vec<u64>>,
}

impl UpdateIssueRequest {
    fn is_empty(&self) -> bool {
        self.add_labels.is_none()
            && self.remove_labels.is_none()
            && self.state_event.is_none()
            && self.assignee_ids.is_none()
    }
}

#[derive(Serialize)]
struct CreateIssueRequest<'a> {
    title: &'a str,
    description: &'a str,
    labels: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    issue_type: Option<&'static str>,
}

#[derive(Serialize)]
struct LinkIssueRequest<'a> {
    target_project_id: &'a str,
    target_issue_iid: String,
    link_type: &'static str,
}

#[derive(Serialize)]
struct GraphqlRequest<'a, V> {
    query: &'a str,
    variables: V,
}

#[derive(Deserialize)]
struct GraphqlResponse<D> {
    data: Option<D>,
    errors: Option<Vec<serde::de::IgnoredAny>>,
}

#[derive(Serialize)]
struct ParentQueryVariables<'a> {
    path: &'a str,
    iid: String,
}

#[derive(Deserialize)]
struct ParentQueryData {
    project: Option<GraphqlProjectDto>,
}

#[derive(Deserialize)]
struct GraphqlProjectDto {
    #[serde(rename = "workItems")]
    work_items: Option<WorkItemsConnectionDto>,
}

#[derive(Deserialize)]
struct WorkItemsConnectionDto {
    nodes: Option<Vec<WorkItemNodeDto>>,
}

#[derive(Deserialize)]
struct WorkItemNodeDto {
    widgets: Option<Vec<WorkItemWidgetDto>>,
}

#[derive(Deserialize)]
struct WorkItemWidgetDto {
    parent: Option<WorkItemParentDto>,
}

#[derive(Deserialize)]
struct WorkItemParentDto {
    iid: Option<String>,
    namespace: Option<WorkItemNamespaceDto>,
}

#[derive(Deserialize)]
struct WorkItemNamespaceDto {
    #[serde(rename = "fullPath")]
    full_path: Option<String>,
}

#[derive(Serialize)]
struct AttachVariables {
    id: String,
    parent: String,
}

#[derive(Deserialize)]
struct AttachData {
    #[serde(rename = "workItemUpdate")]
    work_item_update: Option<WorkItemUpdateDto>,
}

#[derive(Deserialize)]
struct WorkItemUpdateDto {
    errors: Option<Vec<serde::de::IgnoredAny>>,
}

fn read_json<T: serde::de::DeserializeOwned>(
    mut response: ureq::http::Response<ureq::Body>,
) -> Result<T, ProviderError> {
    response
        .body_mut()
        .read_json()
        .map_err(|e| failure(&format!("unreadable response: {e}")))
}

/// Percent-encodes one path segment; a project path's `/` becomes `%2F`, as GitLab asks.
fn encode_segment(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn issue_of(project: &str, issue: IssueDto) -> TrackerIssue {
    let native_id = issue.id.map(|id| id.to_string()).unwrap_or_default();
    let state = match issue.state.as_deref() {
        Some("closed") => "closed",
        _ => "open",
    }
    .to_owned();
    let assignees = issue
        .assignees
        .as_ref()
        .map(|people| {
            people
                .iter()
                .filter_map(|person| person.username.clone())
                .collect()
        })
        .unwrap_or_default();
    let item = item_of(project, issue);
    TrackerIssue {
        id: item.id,
        native_id,
        title: item.title,
        body: item.body,
        state,
        labels: item.labels,
        assignees,
        url: item.url,
        updated: item.updated,
        parent: None,
        author_id: item.author,
        priority: None,
        code: item.code,
        code_tag: item.code_tag,
    }
}

fn bad_value(message: &str) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, message)
}

fn item_of(project: &str, issue: IssueDto) -> SourceItem {
    let iid = issue.iid;
    SourceItem {
        id: format!("{project}#{iid}"),
        title: issue.title,
        body: issue.description.unwrap_or_default(),
        url: issue.web_url,
        labels: issue.labels.unwrap_or_default(),
        author: issue.author.and_then(|author| author.username),
        updated: issue.updated_at,
        code: Some(iid.to_string()),
        code_tag: Some("gl".to_owned()),
        event: None,
    }
}

/// The `rel="next"` target of an RFC 8288 `Link` header.
fn next_link(header: Option<&str>) -> Option<String> {
    header?.split(',').find_map(|part| {
        let (target, params) = part.split_once(';')?;
        params
            .split(';')
            .any(|param| param.trim().replace(' ', "") == "rel=\"next\"")
            .then(|| {
                target
                    .trim()
                    .trim_start_matches('<')
                    .trim_end_matches('>')
                    .to_owned()
            })
    })
}

/// Pagination links must stay on the API origin, so the token is never sent elsewhere.
fn same_origin(candidate: &str, api: &Url) -> bool {
    Url::parse(candidate).is_ok_and(|url| url.origin() == api.origin())
}

/// Checks that a configured page is a plain `https` address with a host and no credentials.
fn https_page(text: &str) -> Result<(), String> {
    let url = Url::parse(text).map_err(|error| error.to_string())?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("must be an https address without credentials".to_owned());
    }
    Ok(())
}

fn failure(message: &str) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_INTERNAL, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    trait FromText: Sized {
        fn from_settings(text: &str) -> Result<Self, String>;
    }

    impl FromText for Gitlab {
        fn from_settings(text: &str) -> Result<Self, String> {
            Gitlab::new(ai6::provider_settings::settings_from_text(
                ai6::bootstrap::format::Format::Toml,
                text,
            )?)
        }
    }

    #[test]
    fn the_facts_name_the_page_the_labels_the_hosts_and_the_credential_variables() {
        let facts = |text: &str| Gitlab::from_settings(text).unwrap().facts().unwrap();
        let public = facts("project = \"g/n\"");
        assert_eq!(public.web.as_deref(), Some("https://gitlab.com/g/n"));
        assert_eq!(
            public.intake_labels,
            ["ai6:ready"],
            "a GitLab instance has an intake label"
        );
        assert_eq!(public.hosts, ["gitlab.com"]);
        for name in ["GITLAB_TOKEN", "GITLAB_ACCESS_TOKEN"] {
            assert!(
                public.credential_variables.iter().any(|v| v == name),
                "{name}"
            );
        }
        let lab = facts(
            "project = \"g/s/n\"
token_env = \"LAB\"
api_url = \"https://gitlab.example/api/v4\"",
        );
        assert_eq!(lab.web.as_deref(), Some("https://gitlab.example/g/s/n"));
        assert!(lab.credential_variables.contains(&"LAB".to_owned()));
    }

    #[test]
    fn link_headers_yield_the_next_page() {
        let header = r#"<https://gitlab.com/api/v4/x?page=2>; rel="next", <https://gitlab.com/api/v4/x?page=1>; rel="first""#;
        assert_eq!(
            next_link(Some(header)).as_deref(),
            Some("https://gitlab.com/api/v4/x?page=2")
        );
        assert_eq!(next_link(Some(r#"<https://a/x>; rel="last""#)), None);
        assert_eq!(next_link(None), None);
    }

    #[test]
    fn settings_reject_unknown_keys_bad_projects_and_insecure_apis() {
        assert!(Gitlab::from_settings("project = \"g/p\"").is_ok());
        assert!(Gitlab::from_settings("project = \"g/sub/p\"").is_ok());
        assert!(Gitlab::from_settings("target = \"g/p\"").is_ok());
        assert!(Gitlab::from_settings("project = \"g/p\"\nlabel = \"x\"").is_err());
        assert!(Gitlab::from_settings("project = \"nope\"").is_err());
        assert!(Gitlab::from_settings("project = \"g/../p\"").is_err());
        assert!(Gitlab::from_settings("project = \"g//p\"").is_err());
        assert!(
            Gitlab::from_settings("project = \"g/p\"\napi_url = \"http://example.com\"").is_err()
        );
        assert!(
            Gitlab::from_settings("project = \"g/p\"\napi_url = \"http://127.0.0.1:9\"").is_ok()
        );
    }

    #[test]
    fn the_board_is_the_projects_boards_unless_the_settings_name_another() {
        let board = |text: &str| Gitlab::from_settings(text).unwrap().board_url().unwrap();
        assert_eq!(
            board("project = \"g/sub/p\"").as_deref(),
            Some("https://gitlab.com/g/sub/p/-/boards")
        );
        assert_eq!(
            board(
                "project = \"g/p\"
api_url = \"https://git.example.com/gitlab/api/v4/\""
            )
            .as_deref(),
            Some("https://git.example.com/gitlab/g/p/-/boards")
        );
        assert_eq!(
            board(
                "project = \"g/p\"
board_url = \"https://gitlab.com/groups/g/-/boards/9\""
            )
            .as_deref(),
            Some("https://gitlab.com/groups/g/-/boards/9")
        );
        assert_eq!(
            board(
                "project = \"g/p\"
api_url = \"http://127.0.0.1:9/api/v4\""
            ),
            None
        );
        assert_eq!(
            board(
                "project = \"g/p\"
api_url = \"https://proxy.example/gl\""
            ),
            None
        );
        assert!(
            Gitlab::from_settings(
                "project = \"g/p\"
board_url = \"http://gitlab.com/g\""
            )
            .is_err()
        );
    }

    #[test]
    fn graphql_and_web_addresses_sit_beside_the_api_root() {
        let gitlab = Gitlab::from_settings("project = \"g/sub/p\"").unwrap();
        assert_eq!(gitlab.graphql_url(), "https://gitlab.com/api/graphql");
        assert_eq!(
            gitlab.web_project().as_deref(),
            Some("https://gitlab.com/g/sub/p")
        );
        assert_eq!(
            gitlab.project_url(),
            "https://gitlab.com/api/v4/projects/g%2Fsub%2Fp"
        );
        let elsewhere = Gitlab::from_settings(
            "project = \"g/p\"\napi_url = \"https://git.example.com/gitlab/api/v4/\"",
        )
        .unwrap();
        assert_eq!(
            elsewhere.graphql_url(),
            "https://git.example.com/gitlab/api/graphql"
        );
        assert_eq!(
            elsewhere.web_project().as_deref(),
            Some("https://git.example.com/gitlab/g/p")
        );
    }

    #[test]
    fn pagination_never_leaves_the_api_origin() {
        let api = Url::parse("https://gitlab.com/api/v4").unwrap();
        assert!(same_origin(
            "https://gitlab.com/api/v4/projects?page=2",
            &api
        ));
        assert!(!same_origin("https://evil.example/projects?page=2", &api));
    }
}
