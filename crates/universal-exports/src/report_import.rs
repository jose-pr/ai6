//! `POST /v1/reports/import`: a Report document read back in.
//!
//! The body is the Markdown `GET /v1/reports/{id}/document` writes: front matter for the fields,
//! the body for the text. Without an `id` it files a new Report; with one it changes the stored
//! Report, from the `revision` the document was read at. The gateway owns `id`, `revision`,
//! `created`, `updated`, `filer` and what follows from them: a document that repeats them must
//! repeat what is stored, and a new Report may not carry them. Everything is checked as the
//! person importing it, by the same rules as filing, revising or marking the Report by hand.
//! `?dry_run=true` reads and checks the document against the stored Report and stores nothing.

use ai6::directorates::m::knowledge::{
    self, KnowledgeCaller, KnowledgeChange, KnowledgeRight, KnowledgeTarget, KnowledgeView,
};
use ai6::directorates::m::report_document::{self, ReportDocument, ReportFrontMatter};
use ai6::directorates::m::reports::{
    LinkFiling, ReportContentView, ReportFiling, ReportSight, ReportView, TearlineFiling, sight,
};
use ai6::directorates::registry::backend::*;
use ai6::directorates::registry::reports::{ReportFiler, ReportFilter, ReportState, is_known_kind};
use axum::Json;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};

use super::{
    ApiError, FiledReport, PersonReader, RevisionConflict, SightRefused, blocking, file_report,
    reader_of, registry_of, shown, unix_timestamp, written,
};
use crate::Gateway;
use crate::refused::{Refused, refused, refused_with};

/// Of those, what a known Report's next revision may change.
const REVISED: [&str; 4] = ["title", "summary", "topics", "compartments"];

/// `?dry_run=true`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Importing {
    #[serde(default)]
    dry_run: bool,
}

/// Reply for `POST /v1/reports/import`.
#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum ImportReply {
    DryRunCreated {
        change: &'static str,
    },
    DryRunChanged {
        change: &'static str,
        id: String,
        fields: Vec<&'static str>,
    },
    Observation {
        change: &'static str,
        #[serde(flatten)]
        report: ReportView,
    },
    Knowledge {
        change: &'static str,
        #[serde(flatten)]
        report: Box<KnowledgeView>,
    },
}

#[derive(Serialize)]
struct DuplicateConflict {
    error: String,
    id: String,
    revision: u64,
}

/// `POST /v1/reports/import` with the document as the body: `201` filed, `200` changed or
/// unchanged, `202` a proposal waiting for a verdict, each with the Report as the person sees it
/// and `change` saying which. `400` for a document that does not read or sets what is not its
/// to set, `409` for a revision that has moved on (with the one it is at), `404` for a Report
/// the person may not read.
pub(crate) async fn import(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Query(importing): Query<Importing>,
    body: String,
) -> Result<(StatusCode, Json<ImportReply>), Refused> {
    let reader = reader_of(&gateway, &headers).await?;
    let registry = registry_of(&gateway)?;
    let document =
        report_document::read(&body).map_err(|reason| refused(StatusCode::BAD_REQUEST, reason))?;
    let at = unix_timestamp()?;
    blocking(move || {
        let (status, answer) = if document.fields.id.is_some() {
            update(registry.as_ref(), &reader, document, importing.dry_run)?
        } else {
            create(registry.as_ref(), &reader, document, importing.dry_run, at)?
        };
        Ok((status, Json(answer)))
    })
    .await
}

fn bad(reason: impl Into<String>) -> Refused {
    refused(StatusCode::BAD_REQUEST, reason)
}

fn present_owned(fields: &ReportFrontMatter) -> Vec<&'static str> {
    let checks: [(&'static str, bool); 15] = [
        ("id", fields.id.is_some()),
        ("revision", fields.revision.is_some()),
        ("created", fields.created.is_some()),
        ("updated", fields.updated.is_some()),
        ("updated_by", fields.updated_by.is_some()),
        ("filer", fields.filer.is_some()),
        ("source", fields.source.is_some()),
        ("reliability", fields.reliability.is_some()),
        ("sight", fields.sight.is_some()),
        ("untrusted", fields.untrusted.is_some()),
        ("exposed", fields.exposed.is_some()),
        ("proposes", fields.proposes.is_some()),
        ("state", fields.state.is_some()),
        ("assessment", fields.assessment.is_some()),
        ("resolution", fields.resolution.is_some()),
    ];
    checks
        .into_iter()
        .filter_map(|(name, present)| present.then_some(name))
        .collect()
}

fn blank_str(value: Option<&str>) -> Option<&str> {
    value.filter(|text| !text.is_empty())
}

fn same_opt_text(doc: &Option<String>, cur: Option<&str>) -> bool {
    blank_str(doc.as_deref()) == blank_str(cur)
}

fn check_owned_matches(
    fields: &ReportFrontMatter,
    current_sight: ReportSight,
    content: &ReportContentView,
) -> Result<(), Refused> {
    let mismatch = |key: &str| {
        Err(bad(format!(
            "{key} is the gateway's, and the stored Report's is not that."
        )))
    };
    if let Some(id) = &fields.id
        && id != &content.id
    {
        return mismatch("id");
    }
    if let Some(created) = fields.created
        && created != content.created
    {
        return mismatch("created");
    }
    if let Some(updated) = fields.updated
        && updated != content.updated
    {
        return mismatch("updated");
    }
    if let Some(updated_by) = &fields.updated_by
        && !same_opt_text(&Some(updated_by.clone()), content.updated_by.as_deref())
    {
        return mismatch("updated_by");
    }
    if let Some(filer) = &fields.filer
        && filer != &content.filer
    {
        return mismatch("filer");
    }
    if let Some(source) = &fields.source
        && !same_opt_text(&Some(source.clone()), Some(&content.source))
    {
        return mismatch("source");
    }
    if let Some(reliability) = fields.reliability
        && reliability != content.reliability
    {
        return mismatch("reliability");
    }
    if let Some(seen) = fields.sight
        && seen != current_sight
    {
        return mismatch("sight");
    }
    if let Some(untrusted) = fields.untrusted
        && untrusted != content.untrusted
    {
        return mismatch("untrusted");
    }
    if let Some(exposed) = fields.exposed
        && exposed != content.exposed
    {
        return mismatch("exposed");
    }
    if let Some(proposes) = &fields.proposes
        && content.proposes.as_ref() != Some(proposes)
    {
        return mismatch("proposes");
    }
    if let Some(state) = fields.state
        && state != content.state
    {
        return mismatch("state");
    }
    if let Some(assessment) = &fields.assessment
        && content.assessment.as_ref() != Some(assessment)
    {
        return mismatch("assessment");
    }
    if let Some(resolution) = &fields.resolution
        && content.resolution.as_ref() != Some(resolution)
    {
        return mismatch("resolution");
    }
    Ok(())
}

/// A new Report: filed as the person, who needs what filing it by hand needs.
fn create(
    registry: &dyn RegistryBackend,
    reader: &PersonReader,
    document: ReportDocument,
    dry_run: bool,
    at: f64,
) -> Result<(StatusCode, ImportReply), Refused> {
    let ReportDocument { fields, text } = document;
    let owned = present_owned(&fields);
    if !owned.is_empty() {
        return Err(bad(format!(
            "{} belong to the gateway, which sets them when a Report is filed: leave them out of a new one.",
            owned.join(", ")
        )));
    }
    let scope = fields.scope.ok_or_else(|| {
        bad("A report names its scope: operation:ID, station:ID, person:ID, global or m.")
    })?;
    let title = fields.title.ok_or_else(|| bad("missing field `title`"))?;
    let filing = ReportFiling {
        title,
        text,
        summary: fields.summary,
        topics: fields.topics.unwrap_or_default(),
        kind: fields.kind,
        severity: fields.severity.map(|severity| severity.as_str().to_owned()),
        priority: fields.priority,
        deadline: fields.deadline,
        information_from: fields.from,
        sub_source: fields.sub_source,
        classification: fields.classification,
        handling: fields.handling,
        compartments: fields.compartments.unwrap_or_default(),
        tearline: fields.tearline.map(|tearline| TearlineFiling {
            text: tearline.text,
            classification: tearline.classification,
            compartments: tearline.compartments,
        }),
        links: fields
            .links
            .unwrap_or_default()
            .into_iter()
            .map(|link| LinkFiling {
                kind: link.kind.as_str().to_owned(),
                id: link.id,
            })
            .collect(),
    };
    if let Some(kind) = filing.kind.clone().filter(|kind| is_known_kind(kind)) {
        let found = registry
            .reports(&ReportFilter::all().in_scope(scope.clone()).of_kind(kind))
            .map_err(|_| Refused::from(ApiError::internal()))?
            .into_iter()
            .find(|each| {
                each.title == filing.title
                    && each.state == ReportState::Standing
                    && reader.reads_report(each)
                    && sight(reader, each, &reader.rules()) == ReportSight::Content
            });
        if let Some(found) = found {
            return Err(refused_with(
                StatusCode::CONFLICT,
                DuplicateConflict {
                    error: format!(
                        "{} is already filed in {scope} as {}: name its id and revision to change it.",
                        filing.title, found.id
                    ),
                    id: found.id,
                    revision: found.revision,
                },
            ));
        }
    }
    if dry_run {
        let known = filing.kind.as_deref().is_some_and(is_known_kind);
        if known && reader.writes_scope(&scope) == KnowledgeRight::Refused {
            return Err(refused(
                StatusCode::FORBIDDEN,
                format!("You may not change what is known in {scope}."),
            ));
        }
        if !known && !reader.files_in(&scope) {
            return Err(refused(
                StatusCode::FORBIDDEN,
                format!("You may not file reports in {scope}."),
            ));
        }
        if !known {
            let filer = ReportFiler::Person {
                person: reader.person.id.clone(),
            };
            filing
                .into_report(
                    scope,
                    filer,
                    [],
                    at,
                    &registry.limits().reports,
                    &reader.settings,
                )
                .map_err(bad)?;
        }
        return Ok((
            StatusCode::OK,
            ImportReply::DryRunCreated { change: "created" },
        ));
    }
    let (status, Json(filed)) = file_report(registry, reader, scope, filing, at)?;
    let change = if status == StatusCode::ACCEPTED {
        "proposed"
    } else {
        "created"
    };
    let reply = match filed {
        FiledReport::Observation(report) => ImportReply::Observation { change, report },
        FiledReport::Knowledge(report) => ImportReply::Knowledge { change, report },
    };
    Ok((status, reply))
}

/// A stored Report: the document must agree with everything the gateway owns, and what it
/// changes must be what that kind of Report lets a person change.
fn update(
    registry: &dyn RegistryBackend,
    reader: &PersonReader,
    document: ReportDocument,
    dry_run: bool,
) -> Result<(StatusCode, ImportReply), Refused> {
    let ReportDocument { fields, text } = document;
    let id = fields
        .id
        .clone()
        .ok_or_else(|| bad("id is the text of a Report's id."))?;
    if ai6::directorates::m::guides::find(&id).is_some() {
        return Err(refused(
            StatusCode::FORBIDDEN,
            "A built-in guide is read only: file a Report with its title in this deployment to override it.",
        ));
    }
    let missing = || refused(StatusCode::NOT_FOUND, "No such report.");
    let report = registry
        .report(&id)
        .ok()
        .flatten()
        .filter(|report| reader.reads_report(report))
        .ok_or_else(missing)?;
    if report.is_known() && sight(reader, &report, &reader.rules()) != ReportSight::Content {
        return Err(missing());
    }
    let current = shown(registry, reader, &report);
    let current_sight = current.sight();
    let Some(content) = current.content() else {
        return Err(refused_with(
            StatusCode::FORBIDDEN,
            SightRefused {
                error: "You are not read in to this report, or not cleared for it.",
                report: &current,
            },
        ));
    };
    let revision = fields
        .revision
        .ok_or_else(|| bad("Name the revision you read, as revision."))?;
    if revision != report.revision {
        return Err(refused_with(
            StatusCode::CONFLICT,
            RevisionConflict {
                error: "The report has changed since this document was read.".to_owned(),
                revision: report.revision,
            },
        ));
    }
    check_owned_matches(&fields, current_sight, content)?;

    // What a document leaves out is empty, except `scope` and `kind`: those stay as filed.
    let mut changed: Vec<&'static str> = Vec::new();
    if fields.scope.as_ref().is_some_and(|s| s != &content.scope) {
        changed.push("scope");
    }
    if fields
        .kind
        .as_deref()
        .is_some_and(|k| blank_str(Some(k)) != blank_str(Some(&content.kind)))
    {
        changed.push("kind");
    }
    if !same_opt_text(&fields.title, Some(&content.title)) {
        changed.push("title");
    }
    if !same_opt_text(&fields.summary, content.summary.as_deref()) {
        changed.push("summary");
    }
    if fields.topics.as_deref().unwrap_or(&[]) != content.topics.as_slice() {
        changed.push("topics");
    }
    if fields.severity != Some(content.severity) {
        changed.push("severity");
    }
    if !same_opt_text(&fields.priority, content.priority.as_deref()) {
        changed.push("priority");
    }
    if fields.deadline != content.deadline {
        changed.push("deadline");
    }
    if fields.from != content.from {
        changed.push("from");
    }
    if !same_opt_text(&fields.sub_source, content.sub_source.as_deref()) {
        changed.push("sub_source");
    }
    if !same_opt_text(&fields.classification, content.classification.as_deref()) {
        changed.push("classification");
    }
    if !same_opt_text(&fields.handling, content.handling.as_deref()) {
        changed.push("handling");
    }
    if fields.compartments.as_deref().unwrap_or(&[]) != content.compartments.as_slice() {
        changed.push("compartments");
    }
    if fields.tearline != content.tearline {
        changed.push("tearline");
    }
    if fields.links.as_deref().unwrap_or(&[]) != content.links.as_slice() {
        changed.push("links");
    }
    if text != content.text {
        changed.push("text");
    }
    if changed.is_empty() {
        return Ok((
            StatusCode::OK,
            ImportReply::Observation {
                change: "unchanged",
                report: current,
            },
        ));
    }
    let revisable = report.is_known()
        && changed
            .iter()
            .all(|key| REVISED.contains(key) || *key == "text");
    if !revisable {
        let what = changed.join(", ");
        return Err(bad(if report.is_known() {
            format!(
                "Importing changes a {}'s title, summary, topics, compartments and text; not {what}.",
                report.kind
            )
        } else {
            format!(
                "A filed Report is not rewritten by importing it ({what}): its markings change at PUT /v1/reports/ID/markings and its verdict at PUT /v1/reports/ID/assessment."
            )
        }));
    }
    let title = fields.title.ok_or_else(|| bad("A report has a title."))?;
    if dry_run {
        return Ok((
            StatusCode::OK,
            ImportReply::DryRunChanged {
                change: "changed",
                id,
                fields: changed,
            },
        ));
    }
    let mut change = KnowledgeChange::new(KnowledgeTarget::Existing { id, revision }, title, text)
        .on_topics(fields.topics.unwrap_or_default())
        .with_compartments(Some(fields.compartments.unwrap_or_default()));
    change.summary = fields.summary;
    let (status, Json(answer)) = written(
        knowledge::write_report(registry, reader, &reader.rules(), change)?,
        false,
    )?;
    let outcome = if status == StatusCode::ACCEPTED {
        "proposed"
    } else {
        "changed"
    };
    Ok((
        status,
        ImportReply::Knowledge {
            change: outcome,
            report: Box::new(answer),
        },
    ))
}
