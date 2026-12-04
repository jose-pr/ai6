//! People register repeatable trials and queue them through the normal Mission intake.

use ai6::directorates::registry::backend::*;
use ai6::directorates::registry::bona_fides::{Origin, Provenance};
use ai6::directorates::registry::trials::{Trial, TrialSuite};
use ai6::wire::trials::{QueueTrial, QueueWork, QueuedTrial};
use ai6::{AuditRecord, Brief, BriefData, Person};
use ai6_diptel::OperationId;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};

use crate::{
    ApiError, GATEWAY_RECEIVER, Gateway, actor_of, authorize_operation_action, bearer,
    ensure_operation_registered, mission_key, resolve_user, unix_timestamp, utc_timestamp,
};

pub(crate) async fn list(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(operation): Path<String>,
) -> Result<Json<Vec<TrialSuite>>, ApiError> {
    let person = resolve_user(&gateway, bearer(&headers)?).await?;
    let operation = OperationId::new(operation).map_err(|_| ApiError::bad_request())?;
    authorize_operation_action(&gateway, person, &operation, "mission.create").await?;
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    ensure_operation_registered(&registry, &operation).await?;
    tokio::task::spawn_blocking(move || registry.trial_suites(operation.as_str()))
        .await
        .map_err(|_| ApiError::internal())?
        .map(Json)
        .map_err(|_| ApiError::internal())
}

pub(crate) async fn put(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(operation): Path<String>,
    Json(suite): Json<TrialSuite>,
) -> Result<(StatusCode, Json<TrialSuite>), ApiError> {
    let person = resolve_user(&gateway, bearer(&headers)?).await?;
    let operation = OperationId::new(operation).map_err(|_| ApiError::bad_request())?;
    authorize_operation_action(&gateway, person.clone(), &operation, "agent.configure").await?;
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    ensure_operation_registered(&registry, &operation).await?;
    let at = unix_timestamp()?;
    let suite = tokio::task::spawn_blocking(move || {
        register_suite(registry.as_ref(), operation.as_str(), &person, suite, at)
    })
    .await
    .map_err(|_| ApiError::internal())??;
    Ok((StatusCode::CREATED, Json(suite)))
}

fn register_suite(
    registry: &dyn RegistryBackend,
    operation: &str,
    person: &Person,
    suite: TrialSuite,
    at: f64,
) -> Result<TrialSuite, ApiError> {
    audit(
        registry,
        operation,
        &actor_of(person),
        "trial.suite.create.requested",
        &suite.id,
        at,
    )?;
    registry
        .put_trial_suite(operation, &suite)
        .map_err(input_error)?;
    Ok(suite)
}

pub(crate) async fn queue(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(operation): Path<String>,
    Json(mut request): Json<QueueTrial>,
) -> Result<(StatusCode, Json<QueuedTrial>), ApiError> {
    let person = resolve_user(&gateway, bearer(&headers)?).await?;
    let operation = OperationId::new(operation).map_err(|_| ApiError::bad_request())?;
    authorize_operation_action(&gateway, person.clone(), &operation, "mission.create").await?;
    // Naming the Agent and route a trial spends is configuring the roster's use, not creating work.
    authorize_operation_action(&gateway, person.clone(), &operation, "agent.configure").await?;
    if let QueueWork::Replay { mission, .. } = &mut request.work {
        authorize_operation_action(&gateway, person.clone(), &operation, "mission.read").await?;
        *mission = mission_key(&gateway, mission).await?;
    }
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    ensure_operation_registered(&registry, &operation).await?;
    let at = unix_timestamp()?;
    let created = utc_timestamp()?;
    let response = tokio::task::spawn_blocking(move || {
        queue_one(
            registry.as_ref(),
            operation.as_str(),
            &person,
            at,
            &created,
            request,
        )
    })
    .await
    .map_err(|_| ApiError::internal())??;
    Ok((StatusCode::ACCEPTED, Json(response)))
}

fn queue_one(
    registry: &dyn RegistryBackend,
    operation: &str,
    person: &Person,
    at: f64,
    created: &str,
    request: QueueTrial,
) -> Result<QueuedTrial, ApiError> {
    let actor = &actor_of(person);
    let QueueTrial { agent, route, work } = request;
    if agent.trim().is_empty()
        || route.handler.trim().is_empty()
        || route.model.as_deref().is_none_or(str::is_empty)
    {
        return Err(ApiError::invalid(
            "a trial needs an Agent, handler and model".to_owned(),
        ));
    }
    let (trial, title, body, origin) = match work {
        QueueWork::Suite { suite, case } => {
            let suite = registry
                .trial_suite(operation, &suite)
                .map_err(input_error)?
                .ok_or_else(ApiError::not_found)?;
            let brief = suite
                .cases
                .into_iter()
                .find(|brief| brief.id == case)
                .ok_or_else(ApiError::not_found)?;
            (
                Trial {
                    suite: Some(suite.id),
                    case,
                    role: suite.role,
                    route,
                    commit: Some(suite.commit),
                    budget: suite.budget,
                    grader: brief.grader,
                },
                brief.title,
                brief.body,
                Origin::Operator,
            )
        }
        QueueWork::Replay {
            mission,
            role,
            budget,
            grader,
        } => {
            let filed = registry
                .filed_brief(&mission)
                .map_err(input_error)?
                .filter(|filed| {
                    filed.brief.operation.as_deref() == Some(operation)
                        && matches!(filed.state.as_str(), "done" | "failed")
                        && filed.brief.data.trial.is_none()
                })
                .ok_or_else(ApiError::not_found)?;
            let commit = filed
                .outcome
                .as_ref()
                .and_then(ai6::MissionOutcome::starting_commit)
                .filter(|commit| !commit.is_empty())
                .map(str::to_owned);
            let commit = match commit {
                Some(commit) => Some(commit),
                None => registry
                    .runs()
                    .map_err(input_error)?
                    .into_iter()
                    .filter(|run| run.mission_id == mission)
                    .filter_map(|run| run.checkpoint?.base)
                    .find(|commit| !commit.is_empty()),
            };
            (
                Trial {
                    suite: None,
                    case: mission,
                    role,
                    route,
                    commit,
                    budget,
                    grader,
                },
                filed.brief.title,
                filed.brief.body,
                Origin::RegistryDrop,
            )
        }
    };
    let baseline = if trial.commit.is_some() {
        "recorded commit".to_owned()
    } else {
        "starting commit unavailable; Operation workspace base will be used".to_owned()
    };
    let entered = registry
        .allot_mission_id(&MissionEntry::person(Some(operation)))
        .map_err(input_error)?;
    let mut brief = Brief {
        title,
        body,
        id: entered.mission_id.clone(),
        mission_id: Some(entered.mission_id),
        handle: Some(entered.handle),
        name: None,
        source: "ai6-trial".to_owned(),
        operation: Some(operation.to_owned()),
        agent: Some(agent),
        role: None,
        tags: Vec::new(),
        stations: Vec::new(),
        priority: 0,
        url: None,
        data: BriefData {
            trial: Some(trial.clone()),
            ..BriefData::default()
        },
        created: created.to_owned(),
        version: 1,
        provenance: None,
    };
    brief.provenance = Some(
        Provenance::new(origin, &brief, GATEWAY_RECEIVER, at as i64)
            .with_principal(actor)
            .with_reference(trial.case.clone()),
    );
    audit(
        registry,
        operation,
        actor,
        "trial.queue.requested",
        &brief.key(),
        at,
    )?;
    registry.submit_brief(&brief).map_err(input_error)?;
    Ok(QueuedTrial {
        mission_id: brief.key(),
        handle: brief.handle,
        trial,
        baseline,
    })
}

fn audit(
    registry: &dyn RegistryBackend,
    operation: &str,
    actor: &str,
    action: &str,
    target: &str,
    at: f64,
) -> Result<(), ApiError> {
    registry
        .record_audit(&AuditRecord {
            id: uuid::Uuid::new_v4().to_string(),
            actor: actor.to_owned(),
            action: action.to_owned(),
            operation: operation.to_owned(),
            resource: None,
            target: target.to_owned(),
            at,
        })
        .map_err(|_| ApiError::internal())
}

fn input_error(error: std::io::Error) -> ApiError {
    match error.kind() {
        std::io::ErrorKind::InvalidInput | std::io::ErrorKind::InvalidData => {
            ApiError::invalid(error.to_string())
        }
        std::io::ErrorKind::AlreadyExists => {
            ApiError::refused(StatusCode::CONFLICT, error.to_string())
        }
        _ => ApiError::internal(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai6::directorates::m::roster::RouteRef;
    use ai6::directorates::registry::store::FileRegistry;

    fn person(id: &str) -> Person {
        Person {
            id: id.to_owned(),
            name: id.to_owned(),
            display_name: None,
            email: None,
            groups: Vec::new(),
            attributes: std::collections::BTreeMap::new(),
        }
    }

    #[test]
    fn trial_audit_records_name_the_key_a_person_signed_in_with() {
        let root = tempfile::tempdir().unwrap();
        let registry = FileRegistry::open(root.path());
        let mut keyed = person("alice");
        ai6::narrow_to_key(&mut keyed, "key-1", &[]);
        let suite: TrialSuite =
            serde_json::from_str(include_str!("../../../examples/trials/suite.json")).unwrap();
        assert!(register_suite(&registry, "G", &keyed, suite, 1.0).is_ok());
        let actors: Vec<String> = registry
            .audit_records()
            .unwrap()
            .into_iter()
            .map(|record| record.actor)
            .collect();
        assert_eq!(actors, ["alice via key key-1"]);
    }

    #[test]
    fn trial_replay_copies_the_brief_and_reports_whether_the_starting_commit_is_known() {
        let root = tempfile::tempdir().unwrap();
        let registry = FileRegistry::open(root.path());
        let suite: TrialSuite =
            serde_json::from_str(include_str!("../../../examples/trials/suite.json")).unwrap();
        for (name, commit) in [
            ("with-commit", Some(suite.commit.as_str())),
            ("legacy", None),
        ] {
            let past: Brief = serde_json::from_value(serde_json::json!({
                "id": name, "operation": "G", "title": "External work",
                "body": "Read the quoted Source brief.", "source": "source:tracker",
                "url": "https://tracker.example.test/example",
                "data": {"source": {
                    "fingerprint": "f", "item": name, "operation": "G", "provider": "tracker"
                }}
            }))
            .unwrap();
            registry.submit_brief(&past).unwrap();
            let claimed = registry.claim_new(Some(&past.key())).unwrap().unwrap();
            registry
                .finish(
                    &claimed,
                    &ai6::MissionOutcome::Done(ai6::Ended {
                        starting_commit: Some(commit.map(str::to_owned)),
                        ..ai6::Ended::default()
                    }),
                    true,
                    None,
                    None,
                )
                .unwrap();
            let queued = queue_one(
                &registry,
                "G",
                &person("test"),
                1.0,
                "2026-01-01T00:00:00Z",
                QueueTrial {
                    agent: "007".to_owned(),
                    route: RouteRef::new("claude", Some("stand-in".to_owned()), None),
                    work: QueueWork::Replay {
                        mission: past.key(),
                        role: suite.role.clone(),
                        budget: suite.budget,
                        grader: suite.cases[0].grader.clone(),
                    },
                },
            )
            .unwrap_or_else(|error| panic!("{}", error.message));
            assert_eq!(queued.trial.commit.as_deref(), commit);
            assert_eq!(queued.baseline.contains("unavailable"), commit.is_none());
            let replay = registry
                .filed_brief(&queued.mission_id)
                .unwrap()
                .unwrap()
                .brief;
            assert_eq!(replay.body, past.body);
            assert_eq!(replay.source, "ai6-trial");
            assert_eq!(replay.operation.as_deref(), Some("G"));
            assert_eq!(replay.agent.as_deref(), Some("007"));
            assert_eq!(replay.created, "2026-01-01T00:00:00Z");
            assert_eq!(replay.id, queued.mission_id);
            assert_eq!(
                replay.mission_id.as_deref(),
                Some(queued.mission_id.as_str())
            );
            assert_eq!(replay.handle, queued.handle);
            assert!(replay.role.is_none() && replay.name.is_none());
            assert!(replay.tags.is_empty() && replay.stations.is_empty());
            assert_eq!((replay.priority, replay.version), (0, 1));
            assert_eq!(replay.data.trial.as_ref(), Some(&queued.trial));
            assert!(replay.data.trial.is_some());
            assert!(replay.url.is_none());
            assert!(replay.data.source.is_none());
            assert!(registry.issue_links(&queued.mission_id).unwrap().is_empty());
        }
    }
}
