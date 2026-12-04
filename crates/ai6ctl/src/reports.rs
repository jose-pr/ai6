//! `ai6ctl reports`: file, list and show Reports through the gateway's `/v1/reports` routes. A
//! Report you are not read in to, or not cleared for, lists by its ID and markings alone.

use std::path::{Path, PathBuf};

use ai6::directorates::m::knowledge::KnowledgeView;
use ai6::directorates::m::reports::{LinkFiling, ReportFiling, ReportView, TearlineFiling};
use ai6::directorates::registry::reports::ReportClearance;
use ai6::wire::refusal::Refusal;
use ai6::wire::reports::{
    AssessRequest, ClearancesReply, FileReport, FiledReport, ForgottenReply, Grant, ReopenRequest,
    ReportListReply, ReportSearchReply, Revision, RevokedReply, SourceStandingReply, VersionsReply,
};
use clap::{Args, Subcommand};
use reqwest::{Client, Method, StatusCode, Url};
use serde::{Deserialize, Serialize};

use crate::access::exchange_typed;
use crate::plain;

#[derive(Debug, Subcommand)]
pub(crate) enum ReportsCommand {
    /// File a Report (needs mission.create on the Operation, or station.configure on the
    /// Station or on config:reports for m). It creates no Mission.
    File(Box<FileArgs>),
    /// List Reports of a scope, or those tied to a Mission, most urgent first; or, with --words,
    /// --topics or --title, search every scope you may read for what is known and observed,
    /// best first (id, kind, title and summary).
    List {
        /// operation:ID, station:ID, person:ID, global or m.
        #[arg(
            long,
            required_unless_present_any = ["mission", "words", "topics", "title", "kind"]
        )]
        scope: Option<String>,
        /// Only those tied to this Mission.
        #[arg(long)]
        mission: Option<String>,
        /// open, assessed, closed or standing.
        #[arg(long)]
        state: Option<String>,
        /// Search: words of the title, summary, topics and text.
        #[arg(long)]
        words: Option<String>,
        /// Search: only Reports on each of these topics, comma separated.
        #[arg(long)]
        topics: Option<String>,
        /// Search: only Reports whose title holds each of these words.
        #[arg(long)]
        title: Option<String>,
        /// Search: only this kind (memory, tradecraft, rule, contact, finding, ...).
        #[arg(long)]
        kind: Option<String>,
    },
    /// Write a memory, tradecraft, rule or contact as its next revision, from the revision you
    /// read (the write is refused once it has moved on).
    Revise {
        /// Its ID.
        id: String,
        /// The revision you read.
        #[arg(long)]
        revision: u64,
        /// One line naming it.
        #[arg(long)]
        title: String,
        /// Its whole new text.
        #[arg(long)]
        text: String,
        /// One line saying what it is for.
        #[arg(long)]
        summary: Option<String>,
        /// Topics, comma separated.
        #[arg(long, value_delimiter = ',')]
        topics: Vec<String>,
    },
    /// Forget a memory with its revisions, or retire tradecraft, a rule or a contact (closed,
    /// resolution retired, kept). Where you may only propose it, it waits for a verdict.
    Forget {
        /// Its ID.
        id: String,
        /// The revision you read, when it must still be that one.
        #[arg(long)]
        revision: Option<u64>,
    },
    /// What a memory, tradecraft, rule or contact held before its later revisions.
    Versions {
        /// Its ID.
        id: String,
    },
    /// Show one Report as far as you may read it.
    Show {
        /// Its ID.
        id: String,
        /// `md` prints its Markdown document: every field but the text as front matter.
        #[arg(short = 'o', long, value_parser = ["text", "md"], default_value = "text")]
        output: String,
    },
    /// Write every Report a search or scope lists as a Markdown document, one file each under
    /// `DIR/KIND/`. What you may not read is not written; Reports listed by their markings alone
    /// are counted, since the listing already told you they exist.
    Export {
        /// The directory the files go in (made when missing).
        dir: PathBuf,
        /// operation:ID, station:ID, person:ID, global or m.
        #[arg(
            long,
            required_unless_present_any = ["mission", "words", "topics", "title", "kind"]
        )]
        scope: Option<String>,
        /// Only those tied to this Mission.
        #[arg(long)]
        mission: Option<String>,
        /// open, assessed, closed or standing.
        #[arg(long)]
        state: Option<String>,
        /// Words of the title, summary, topics and text.
        #[arg(long)]
        words: Option<String>,
        /// Only Reports on each of these topics, comma separated.
        #[arg(long)]
        topics: Option<String>,
        /// Only Reports whose title holds each of these words.
        #[arg(long)]
        title: Option<String>,
        /// Only this kind.
        #[arg(long)]
        kind: Option<String>,
    },
    /// File or change Reports from Markdown documents (`ai6ctl apply -f` reads them the same
    /// way): without an `id` in the front matter a new Report, with one the stored Report at
    /// the `revision` read. The front matter holds the fields, the body the text.
    Import {
        /// Documents, or directories of `.md` files.
        #[arg(required = true)]
        files: Vec<PathBuf>,
        /// Check them against the stored Reports and say what would change; store nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Assess an open Report (needs mission.control on its Operation and reading it): `mission`
    /// (a Source item is queued as a brief; any other names its Mission with --mission),
    /// `duplicate` or `related` (name what with --of), `no_action`, `awaiting` (--question and
    /// --wait-seconds, its deadline), `later` (--wait-seconds, --condition or both) or `decision`
    /// (--question, filed as green ink of kind decision). Nothing becomes a Mission without this
    /// or the Operation's charge assessing it.
    Assess(Box<AssessArgs>),
    /// Open an assessed or closed Report again (the same authority as assessing it): the answer
    /// to what it awaited arrived, or the condition it waited for is met.
    Reopen {
        /// The Report's ID.
        id: String,
        /// Why it comes back.
        #[arg(long)]
        reason: String,
    },
    /// A source's reliability, how it was earned and the closed Reports behind it, by the key a
    /// Report shows as its source (`source:NAME`, `agent:CODENAME`, `person:ID`, `probe:NAME`,
    /// `review` or `watchdog`).
    Source {
        /// The source's key.
        key: String,
    },
    /// Who is cleared for which classification: list, grant or revoke (access.read, and
    /// access.manage to change, on config:reports). A change holds from the next request.
    Clearance {
        #[command(subcommand)]
        command: ClearanceCommand,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum ClearanceCommand {
    /// List each subject and the classification it reads up to.
    List,
    /// Clear a subject up to a classification, replacing what it had.
    Grant {
        /// person:ID, group:NAME or agent:CODENAME.
        subject: String,
        /// One of the deployment's classifications.
        classification: String,
    },
    /// Take a subject's clearance away.
    Revoke {
        /// person:ID, group:NAME or agent:CODENAME.
        subject: String,
    },
}

/// What `ai6ctl reports assess` takes.
#[derive(Debug, Args)]
pub(crate) struct AssessArgs {
    /// The Report's ID.
    id: String,
    /// What it becomes: for what an Agent proposed of a known kind, `accepted` (it stands, or
    /// becomes its target's next revision) or `no_action`.
    #[arg(value_parser = ["mission", "duplicate", "related", "no_action", "awaiting", "later", "decision", "accepted"])]
    assessment: String,
    /// Why, kept apart from the Report's own words.
    #[arg(long)]
    reason: String,
    /// For duplicate or related: the Report, Mission or evidence.
    #[arg(long, required_if_eq_any([("assessment", "duplicate"), ("assessment", "related")]))]
    of: Option<String>,
    /// For mission: the Mission proposed or amended for it.
    #[arg(long)]
    mission: Option<String>,
    /// For mission: the Agent role the first run of a Source item takes, one of the roster's.
    #[arg(long)]
    role: Option<String>,
    /// For awaiting: what is asked. For decision: what those who sign are asked.
    #[arg(long, required_if_eq_any([("assessment", "awaiting"), ("assessment", "decision")]))]
    question: Option<String>,
    /// For awaiting: who or what is asked.
    #[arg(long)]
    ask: Option<String>,
    /// For awaiting: how far the question goes, a handling mark the Report's own allows.
    #[arg(long)]
    via: Option<String>,
    /// For later: what it waits for.
    #[arg(long)]
    condition: Option<String>,
    /// For awaiting (its deadline) and later (its date): seconds until it comes back.
    #[arg(long, required_if_eq("assessment", "awaiting"))]
    wait_seconds: Option<u64>,
    /// How far the information is believed, 1 (confirmed) to 6 (cannot be judged).
    #[arg(long)]
    credibility: Option<u8>,
    /// From the deployment's priorities.
    #[arg(long)]
    priority: Option<String>,
    /// How likely what it says is, in the probability yardstick's words (remote chance,
    /// highly unlikely, unlikely, realistic possibility, likely, highly likely, almost
    /// certain); give --confidence with it.
    #[arg(long, requires = "confidence")]
    likelihood: Option<String>,
    /// high, moderate or low.
    #[arg(long, requires = "likelihood")]
    confidence: Option<String>,
}

/// What `ai6ctl reports file` takes.
#[derive(Debug, Args)]
pub(crate) struct FileArgs {
    /// operation:ID, station:ID, person:ID, global or m.
    scope: String,
    /// One line saying what it is for, which a search lists beside the title.
    #[arg(long)]
    summary: Option<String>,
    /// Topics a search and a facet use, comma separated.
    #[arg(long, value_delimiter = ',')]
    topics: Vec<String>,
    /// One line naming it.
    #[arg(long)]
    title: String,
    /// What was observed.
    #[arg(long)]
    text: String,
    /// A short label; finding by default. memory, tradecraft, rule and contact are what is
    /// known: they stand at once where you may write the scope, otherwise they wait for a verdict.
    #[arg(long)]
    kind: Option<String>,
    /// info, warning or critical; info by default.
    #[arg(long)]
    severity: Option<String>,
    /// From the deployment's priorities (critical, high, normal, low by default).
    #[arg(long)]
    priority: Option<String>,
    /// When it needs an answer by, as Unix seconds.
    #[arg(long)]
    deadline: Option<f64>,
    /// From the deployment's classifications; unset is the lowest.
    #[arg(long)]
    classification: Option<String>,
    /// From the deployment's handling marks.
    #[arg(long)]
    handling: Option<String>,
    /// Compartments a reader must each be read in to, comma separated.
    #[arg(long, value_delimiter = ',')]
    compartments: Vec<String>,
    /// A sanitised part, shown in its place to those cleared only for its marking.
    #[arg(long)]
    tearline: Option<String>,
    /// The tearline's classification, no higher than the Report's.
    #[arg(long, requires = "tearline")]
    tearline_classification: Option<String>,
    /// What it is tied to, as KIND:ID (mission, report, decision or evidence); repeatable.
    #[arg(long = "link")]
    links: Vec<String>,
}

fn address(server: &Url, segments: &[&str]) -> Result<Url, String> {
    let mut url = server.clone();
    url.path_segments_mut()
        .map_err(|_| "Universal Exports URL cannot contain path segments".to_owned())?
        .push("v1")
        .extend(segments);
    Ok(url)
}

/// `/v1/reports` with each filter that is given.
fn list_url(server: &Url, filters: [(&str, Option<String>); 7]) -> Result<Url, String> {
    let mut url = address(server, &["reports"])?;
    {
        let mut query = url.query_pairs_mut();
        for (key, value) in filters {
            if let Some(value) = value {
                query.append_pair(key, &value);
            }
        }
    }
    Ok(url)
}

/// `text` with what is not safe in a file name replaced.
fn file_name(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// A Report's document, as the Markdown alone.
async fn fetch_document(
    client: &Client,
    token: &str,
    url: Url,
) -> Result<(StatusCode, String), String> {
    let response = client
        .get(url)
        .bearer_auth(token)
        .header("accept", "text/markdown")
        .send()
        .await
        .map_err(|error| crate::contact_failure(&error))?;
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    Ok((status, body))
}

/// The `.md` files `paths` name: each file, and a directory's, in name order, folders and all.
pub(crate) fn markdown_files(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let mut found = Vec::new();
    for path in paths {
        let metadata =
            std::fs::metadata(path).map_err(|error| format!("{}: {error}", path.display()))?;
        if metadata.is_dir() {
            let mut inside = Vec::new();
            for entry in
                std::fs::read_dir(path).map_err(|error| format!("{}: {error}", path.display()))?
            {
                let inner = entry
                    .map_err(|error| format!("{}: {error}", path.display()))?
                    .path();
                if inner.is_dir() || is_markdown(&inner) {
                    inside.push(inner);
                }
            }
            inside.sort();
            found.extend(markdown_files(&inside)?);
        } else {
            found.push(path.clone());
        }
    }
    Ok(found)
}

/// Whether `path` names a Markdown document.
pub(crate) fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(extension.to_ascii_lowercase().as_str(), "md" | "markdown")
        })
}

/// Imports each document in turn, printing its ID, what became of it and its title. A document
/// What importing a document answers: what became of it, and the Report it is.
#[derive(Debug, Deserialize)]
struct Imported {
    change: String,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    title: Option<String>,
}

/// Imports each document in turn, printing its ID, what became of it and its title. A document
/// the gateway refuses stops the run, after the ones before it were stored.
pub(crate) async fn import_documents(
    client: &Client,
    server: &Url,
    token: &str,
    files: &[PathBuf],
    dry_run: bool,
) -> Result<(), String> {
    let files = markdown_files(files)?;
    if files.is_empty() {
        return Err("no Markdown document to import".to_owned());
    }
    for file in files {
        let document = std::fs::read_to_string(&file)
            .map_err(|error| format!("{}: {error}", file.display()))?;
        let mut url = address(server, &["reports", "import"])?;
        if dry_run {
            url.query_pairs_mut().append_pair("dry_run", "true");
        }
        let response = client
            .post(url)
            .bearer_auth(token)
            .header("content-type", "text/markdown")
            .body(document)
            .send()
            .await
            .map_err(|error| crate::contact_failure(&error))?;
        let status = response.status();
        if !status.is_success() {
            let reason = response
                .json::<Refusal>()
                .await
                .ok()
                .and_then(|refusal| refusal.error)
                .map_or_else(String::new, |reason| format!(": {}", plain(&reason)));
            return Err(format!(
                "{}: Universal Exports returned HTTP {status}{reason}",
                file.display()
            ));
        }
        let answer: Imported = response.json().await.map_err(|_| {
            format!(
                "{}: Universal Exports sent an invalid reply",
                file.display()
            )
        })?;
        let change = plain(&answer.change);
        let verb = if dry_run {
            format!("would be {change}")
        } else {
            change
        };
        println!(
            "{}\t{verb}\t{}",
            plain(answer.id.as_deref().unwrap_or_default()),
            plain(answer.title.as_deref().unwrap_or_default())
        );
    }
    Ok(())
}

fn link_of(text: &str) -> Result<LinkFiling, String> {
    let (kind, id) = text
        .split_once(':')
        .filter(|(kind, id)| !kind.is_empty() && !id.is_empty())
        .ok_or_else(|| format!("{text:?} is not a link: use KIND:ID"))?;
    Ok(LinkFiling {
        kind: kind.to_owned(),
        id: id.to_owned(),
    })
}

/// The markings a Report carries, as one word: classification and handling, then the
/// compartments.
fn markings(
    classification: Option<&str>,
    handling: Option<&str>,
    compartments: &[String],
) -> String {
    let mut marks: Vec<String> = [classification, handling]
        .into_iter()
        .flatten()
        .map(plain)
        .collect();
    let compartments = compartments
        .iter()
        .map(|compartment| plain(compartment))
        .collect::<Vec<_>>()
        .join(",");
    if !compartments.is_empty() {
        marks.push(compartments);
    }
    marks.join("/")
}

/// The markings of a Report at whatever sight the person has of it.
fn markings_of(report: &ReportView) -> String {
    match report {
        ReportView::Markings(view) => markings(
            view.classification.as_deref(),
            view.handling.as_deref(),
            &view.compartments,
        ),
        ReportView::Tearline(view) => markings(
            view.classification.as_deref(),
            view.handling.as_deref(),
            &view.compartments,
        ),
        ReportView::Content(view) => markings(
            view.classification.as_deref(),
            view.handling.as_deref(),
            &view.compartments,
        ),
        _ => String::new(),
    }
}

fn print_listed(reports: &[ReportView]) {
    println!("ID\tSCOPE\tPRIORITY\tSTATE\tSEVERITY\tMARKINGS\tTITLE");
    for report in reports {
        let (priority, state, severity, title) = match report {
            ReportView::Content(view) => (
                view.priority.as_deref(),
                view.state.as_str(),
                view.severity.as_str(),
                plain(&view.title),
            ),
            ReportView::Tearline(view) => (
                view.priority.as_deref(),
                view.state.as_str(),
                view.severity.as_str(),
                "(tearline)".to_owned(),
            ),
            _ => (None, "", "", "(withheld)".to_owned()),
        };
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}",
            plain(report.id()),
            report.scope(),
            plain(priority.unwrap_or_default()),
            state,
            severity,
            markings_of(report),
            title,
        );
    }
}

fn print_found(found: &ReportSearchReply) {
    println!("ID\tSCOPE\tKIND\tSTATE\tTITLE\tSUMMARY");
    for report in &found.reports {
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}",
            plain(&report.id),
            report.scope,
            plain(&report.kind),
            report.state.as_str(),
            plain(&report.title),
            plain(report.summary.as_deref().unwrap_or_default()),
        );
    }
    println!("{} found", found.total);
}

/// The `PUT`, `POST` or `DELETE` of a report route: its URL and the answer's type are the
/// caller's.
async fn call<T: serde::de::DeserializeOwned>(
    (client, token): (&Client, &str),
    method: Method,
    url: Url,
    body: Option<&impl Serialize>,
) -> Result<T, String> {
    exchange_typed(client, token, method, url, None, body).await
}

pub(crate) async fn run(
    client: &Client,
    server: &Url,
    token: &str,
    command: ReportsCommand,
) -> Result<(), String> {
    let by = (client, token);
    match command {
        ReportsCommand::File(args) => {
            let FileArgs {
                scope,
                summary,
                topics,
                title,
                text: body,
                kind,
                severity,
                priority,
                deadline,
                classification,
                handling,
                compartments,
                tearline,
                tearline_classification,
                links,
            } = *args;
            let links = links
                .iter()
                .map(|link| link_of(link))
                .collect::<Result<Vec<_>, _>>()?;
            let filing = FileReport::of(
                scope,
                ReportFiling {
                    title,
                    text: body,
                    summary,
                    topics,
                    kind,
                    severity,
                    priority,
                    deadline,
                    information_from: None,
                    sub_source: None,
                    classification,
                    handling,
                    compartments,
                    tearline: tearline.map(|text| TearlineFiling {
                        text,
                        classification: tearline_classification,
                        compartments: Vec::new(),
                    }),
                    links,
                },
            );
            let filed: FiledReport = call(
                by,
                Method::POST,
                address(server, &["reports"])?,
                Some(&filing),
            )
            .await?;
            let (id, scope) = match &filed {
                FiledReport::Observation(view) => (view.id(), view.scope()),
                FiledReport::Knowledge(view) => (view.id.as_str(), &view.scope),
            };
            println!("{}\t{scope}", plain(id));
        }
        ReportsCommand::List {
            scope,
            mission,
            state,
            words,
            topics,
            title,
            kind,
        } => {
            let searching =
                words.is_some() || topics.is_some() || title.is_some() || kind.is_some();
            let url = list_url(
                server,
                [
                    ("scope", scope),
                    ("mission", mission),
                    ("state", state),
                    ("words", words),
                    ("topics", topics),
                    ("title", title),
                    ("kind", kind),
                ],
            )?;
            if searching {
                let found: ReportSearchReply = call(by, Method::GET, url, None::<&()>).await?;
                print_found(&found);
            } else {
                let listed: ReportListReply = call(by, Method::GET, url, None::<&()>).await?;
                print_listed(&listed.reports);
            }
        }
        ReportsCommand::Revise {
            id,
            revision,
            title,
            text: body,
            summary,
            topics,
        } => {
            let revised = Revision {
                revision,
                title,
                text: body,
                summary,
                topics,
                compartments: None,
            };
            let written: KnowledgeView = call(
                by,
                Method::PUT,
                address(server, &["reports", &id])?,
                Some(&revised),
            )
            .await?;
            println!(
                "{}\t{}\t{}",
                plain(&written.id),
                written.state.as_str(),
                written.revision
            );
        }
        ReportsCommand::Forget { id, revision } => {
            let mut url = address(server, &["reports", &id])?;
            if let Some(revision) = revision {
                url.query_pairs_mut()
                    .append_pair("revision", &revision.to_string());
            }
            let gone: ForgottenReply = call(by, Method::DELETE, url, None::<&()>).await?;
            match gone {
                ForgottenReply::Forgotten { forgotten } => {
                    println!("{}\tforgotten", plain(&forgotten));
                }
                ForgottenReply::Knowledge(view) => {
                    println!("{}\t{}", plain(&view.id), view.state.as_str());
                }
            }
        }
        ReportsCommand::Versions { id } => {
            let held: VersionsReply = call(
                by,
                Method::GET,
                address(server, &["reports", &id, "versions"])?,
                None::<&()>,
            )
            .await?;
            println!("REVISION\tUPDATED_BY\tTITLE");
            for version in &held.versions {
                println!(
                    "{}\t{}\t{}",
                    version.revision,
                    plain(version.updated_by.as_deref().unwrap_or_default()),
                    plain(&version.title)
                );
            }
        }
        ReportsCommand::Assess(args) => {
            let AssessArgs {
                id,
                assessment,
                reason,
                of,
                mission,
                role,
                question,
                ask,
                via,
                condition,
                wait_seconds,
                credibility,
                priority,
                likelihood,
                confidence,
            } = *args;
            let body = AssessRequest {
                assessment,
                reason,
                of,
                mission,
                role,
                question,
                ask,
                via,
                condition,
                wait_seconds,
                credibility,
                priority,
                likelihood,
                confidence,
            };
            let decided: ReportView = call(
                by,
                Method::PUT,
                address(server, &["reports", &id, "assessment"])?,
                Some(&body),
            )
            .await?;
            let (state, verdict) = match &decided {
                ReportView::Content(view) => (
                    view.state.as_str(),
                    view.assessment
                        .as_ref()
                        .map_or("", |assessment| assessment.verdict.as_str()),
                ),
                ReportView::Tearline(view) => (view.state.as_str(), ""),
                _ => ("", ""),
            };
            println!("{}\t{state}\t{}", plain(decided.id()), plain(verdict));
        }
        ReportsCommand::Reopen { id, reason } => {
            let opened: ReportView = call(
                by,
                Method::POST,
                address(server, &["reports", &id, "reopen"])?,
                Some(&ReopenRequest { reason }),
            )
            .await?;
            let state = match &opened {
                ReportView::Content(view) => view.state.as_str(),
                ReportView::Tearline(view) => view.state.as_str(),
                _ => "",
            };
            println!("{}\t{state}", plain(opened.id()));
        }
        ReportsCommand::Source { key } => {
            let source: SourceStandingReply = call(
                by,
                Method::GET,
                address(server, &["reports", "sources", &key])?,
                None::<&()>,
            )
            .await?;
            println!("source\t{}", plain(&source.source));
            println!("reliability\t{}", source.reliability.as_str());
            println!("counted\t{}", source.counted);
            println!("confirmed\t{}", source.confirmed);
            println!("rated\t{}", source.rated);
            print_listed(&source.reports);
        }
        ReportsCommand::Clearance { command } => {
            run_clearance(by, server, command).await?;
        }
        ReportsCommand::Show { id, output } if output == "md" => {
            let (status, markdown) = fetch_document(
                client,
                token,
                address(server, &["reports", &id, "document"])?,
            )
            .await?;
            if !status.is_success() {
                return Err(format!("Universal Exports returned HTTP {status}"));
            }
            print!("{markdown}");
            if !markdown.ends_with('\n') {
                println!();
            }
        }
        ReportsCommand::Export {
            dir,
            scope,
            mission,
            state,
            words,
            topics,
            title,
            kind,
        } => {
            let url = list_url(
                server,
                [
                    ("scope", scope),
                    ("mission", mission),
                    ("state", state),
                    ("words", words),
                    ("topics", topics),
                    ("title", title),
                    ("kind", kind),
                ],
            )?;
            let listed: ReportListReply = call(by, Method::GET, url, None::<&()>).await?;
            let (mut written, mut markings_only) = (0usize, 0usize);
            for report in &listed.reports {
                let id = plain(report.id());
                let (status, markdown) = fetch_document(
                    client,
                    token,
                    address(server, &["reports", &id, "document"])?,
                )
                .await?;
                if status == StatusCode::FORBIDDEN {
                    markings_only += 1;
                    continue;
                }
                if !status.is_success() {
                    continue;
                }
                let kind = match report {
                    ReportView::Content(view) => Some(view.kind.as_str()),
                    ReportView::Tearline(view) => Some(view.kind.as_str()),
                    _ => None,
                }
                .filter(|kind| !kind.is_empty());
                let folder = dir.join(file_name(kind.unwrap_or("report")));
                std::fs::create_dir_all(&folder)
                    .map_err(|error| format!("{}: {error}", folder.display()))?;
                let path = folder.join(format!("{}.md", file_name(&id)));
                std::fs::write(&path, markdown)
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                written += 1;
            }
            println!("{written} written to {}", dir.display());
            if markings_only > 0 {
                println!("{markings_only} listed by their markings alone, not written");
            }
        }
        ReportsCommand::Import { files, dry_run } => {
            import_documents(client, server, token, &files, dry_run).await?;
        }
        ReportsCommand::Show { id, .. } => {
            let report: ReportView = call(
                by,
                Method::GET,
                address(server, &["reports", &id])?,
                None::<&()>,
            )
            .await?;
            print_report(&report);
        }
    }
    Ok(())
}

/// A Report as `reports show` prints it, as far as the person may see it.
fn print_report(report: &ReportView) {
    let line = |key: &str, value: &str| println!("{key}\t{}", plain(value));
    line("id", report.id());
    println!("scope\t{}", report.scope());
    let (kind, severity, state, priority, source) = match report {
        ReportView::Content(view) => (
            view.kind.as_str(),
            view.severity.as_str(),
            view.state.as_str(),
            view.priority.as_deref().unwrap_or_default(),
            view.source.as_str(),
        ),
        ReportView::Tearline(view) => (
            view.kind.as_str(),
            view.severity.as_str(),
            view.state.as_str(),
            view.priority.as_deref().unwrap_or_default(),
            "",
        ),
        _ => ("", "", "", "", ""),
    };
    line("kind", kind);
    line("severity", severity);
    line("state", state);
    line("priority", priority);
    line("source", source);
    if let ReportView::Content(view) = report {
        let topics = view
            .topics
            .iter()
            .map(|topic| plain(topic))
            .collect::<Vec<_>>()
            .join(",");
        if !topics.is_empty() {
            println!("topics\t{topics}");
        }
        if let Some(summary) = &view.summary {
            line("summary", summary);
        }
        if let Some(updated_by) = &view.updated_by {
            line("updated_by", updated_by);
        }
        println!("revision\t{}", view.revision);
        if view.exposed {
            println!("exposed\ttrue");
        }
    }
    println!("markings\t{}", markings_of(report));
    println!(
        "reliability\t{}",
        match report {
            ReportView::Content(view) => view.reliability.as_str(),
            _ => "",
        }
    );
    let untrusted = match report {
        ReportView::Content(view) => view.untrusted,
        ReportView::Tearline(view) => view.untrusted,
        _ => false,
    };
    if untrusted {
        println!("untrusted\ttrue");
    }
    match report {
        ReportView::Tearline(_) => println!("shown\ttearline"),
        ReportView::Content(view) => line("title", &view.title),
        _ => line("title", ""),
    }
    println!();
    println!("{}", plain(report.text().unwrap_or_default()));
}

async fn run_clearance(
    by: (&Client, &str),
    server: &Url,
    command: ClearanceCommand,
) -> Result<(), String> {
    match command {
        ClearanceCommand::List => {
            let listed: ClearancesReply = call(
                by,
                Method::GET,
                address(server, &["reports", "clearances"])?,
                None::<&()>,
            )
            .await?;
            println!("SUBJECT\tCLASSIFICATION\tBY");
            for clearance in &listed.clearances {
                println!(
                    "{}\t{}\t{}",
                    plain(&clearance.subject),
                    plain(&clearance.classification),
                    plain(&clearance.by),
                );
            }
        }
        ClearanceCommand::Grant {
            subject,
            classification,
        } => {
            let granted: ReportClearance = call(
                by,
                Method::PUT,
                address(server, &["reports", "clearances", &subject])?,
                Some(&Grant { classification }),
            )
            .await?;
            println!(
                "granted\t{}\t{}",
                plain(&granted.subject),
                plain(&granted.classification)
            );
        }
        ClearanceCommand::Revoke { subject } => {
            let revoked: RevokedReply = call(
                by,
                Method::DELETE,
                address(server, &["reports", "clearances", &subject])?,
                None::<&()>,
            )
            .await?;
            let word = if revoked.revoked {
                "revoked"
            } else {
                "none held"
            };
            println!("{word}\t{}", plain(&subject));
        }
    }
    Ok(())
}
