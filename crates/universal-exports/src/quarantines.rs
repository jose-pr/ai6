//! Lifting a quarantine: the Agents held, why, and the verb that ends it with a stated reason.
//!
//! A person lifts the record of one Operation under that Operation's `agent.configure`, and the
//! record of every Operation under `agent.configure` on `config:agent`. Either way the reason is
//! required, audited with who lifted it, and kept in the Registry's audit history beside the
//! quarantine's own reason.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use ai6::directorates::registry::quarantine::Quarantine;
use ai6::directorates::registry::store::AuditRecord;

use crate::{
    ApiError, BoardRun, Gateway, OperationId, authorize_operation_action,
    authorize_resource_action, authorized_board_runs, bearer, resolve_user, unix_timestamp,
    valid_agent_id,
};

/// The resource a quarantine of every Operation is held on.
const ROOT: &str = "config:agent";

/// The body of a lift.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Lift {
    reason: String,
}

impl Lift {
    /// The reason as stored: trimmed, 1 to 512 characters, no control characters.
    fn reason(&self) -> Result<String, ApiError> {
        let reason = self.reason.trim().to_owned();
        if reason.is_empty() || reason.chars().count() > 512 || reason.chars().any(char::is_control)
        {
            return Err(ApiError::bad_request());
        }
        Ok(reason)
    }
}

/// What a lift came to.
#[derive(Serialize)]
pub(crate) struct Lifted {
    /// The Missions this Station-independent record held that return to their queues at the
    /// Stations' next pass.
    missions: usize,
}

/// A quarantine record with the Missions it holds.
#[derive(Serialize)]
pub(crate) struct Held {
    #[serde(flatten)]
    record: Quarantine,
    /// The Missions of the Agent that are held, by Mission ID.
    missions: Vec<String>,
}

fn held_by(record: &Quarantine, runs: &[BoardRun]) -> Vec<String> {
    let mut held: Vec<String> = runs
        .iter()
        .filter(|run| {
            run.state.as_deref() == Some("quarantined")
                && run
                    .agent
                    .as_deref()
                    .is_some_and(|agent| record.covers(agent, Some(&run.operation_id)))
        })
        .map(|run| run.mission_id.clone())
        .collect();
    held.sort();
    held.dedup();
    held
}

/// `GET /v1/user/quarantine`: every quarantine, each with the Missions it holds.
pub(crate) async fn list_all(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
) -> Result<Json<Vec<Held>>, ApiError> {
    let person = resolve_user(&gateway, bearer(&headers)?).await?;
    authorize_resource_action(&gateway, person, ROOT.to_owned(), "agent.configure").await?;
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let records = tokio::task::spawn_blocking(move || registry.quarantines())
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?;
    let runs = authorized_board_runs(&gateway, &headers).await?;
    Ok(Json(
        records
            .into_iter()
            .map(|record| Held {
                missions: held_by(&record, &runs),
                record,
            })
            .collect(),
    ))
}

/// `POST /v1/user/operations/{operation_id}/quarantine/{agent_id}/release` with `{"reason"}`.
pub(crate) async fn release_operation(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path((operation_id, agent_id)): Path<(String, String)>,
    Json(request): Json<Lift>,
) -> Result<Json<Lifted>, ApiError> {
    let person = resolve_user(&gateway, bearer(&headers)?).await?;
    let operation_id = OperationId::new(operation_id).map_err(|_| ApiError::bad_request())?;
    if !valid_agent_id(&agent_id) {
        return Err(ApiError::bad_request());
    }
    let reason = request.reason()?;
    authorize_operation_action(&gateway, person.clone(), &operation_id, "agent.configure").await?;
    // Only this Operation's own record is lifted here; one of every Operation goes through
    // `release_all`.
    lift(
        &gateway,
        &headers,
        &person,
        (&agent_id, Some(operation_id.as_str())),
        &reason,
    )
    .await
}

/// `POST /v1/user/quarantine/{agent_id}/release` with `{"reason"}`: the record of every
/// Operation.
pub(crate) async fn release_all(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Path(agent_id): Path<String>,
    Json(request): Json<Lift>,
) -> Result<Json<Lifted>, ApiError> {
    let person = resolve_user(&gateway, bearer(&headers)?).await?;
    if !valid_agent_id(&agent_id) {
        return Err(ApiError::bad_request());
    }
    let reason = request.reason()?;
    authorize_resource_action(&gateway, person.clone(), ROOT.to_owned(), "agent.configure").await?;
    lift(&gateway, &headers, &person, (&agent_id, None), &reason).await
}

async fn lift(
    gateway: &Gateway,
    headers: &HeaderMap,
    person: &ai6::Person,
    (agent, operation): (&str, Option<&str>),
    reason: &str,
) -> Result<Json<Lifted>, ApiError> {
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let held = {
        let record = Quarantine::new(agent, operation.map(str::to_owned), "", "", 1.0);
        held_by(&record, &authorized_board_runs(gateway, headers).await?).len()
    };
    let (target, scope) = (agent.to_owned(), operation.map(str::to_owned));
    let released = {
        let registry = registry.clone();
        tokio::task::spawn_blocking(move || registry.release_quarantine(&target, scope.as_deref()))
            .await
            .map_err(|_| ApiError::internal())?
            .map_err(|_| ApiError::internal())?
    };
    if !released {
        return Err(ApiError::from(crate::GatewayError::NotFound));
    }
    let audit = AuditRecord {
        id: Uuid::new_v4().to_string(),
        actor: crate::actor_of(person),
        action: "agent.quarantine.release".to_owned(),
        operation: operation.unwrap_or_default().to_owned(),
        resource: operation.is_none().then(|| ROOT.to_owned()),
        target: format!("{agent}: {reason}").chars().take(512).collect(),
        at: unix_timestamp()?,
    };
    tokio::task::spawn_blocking(move || registry.record_audit(&audit))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?;
    Ok(Json(Lifted { missions: held }))
}

#[cfg(test)]
mod tests {
    use ai6::directorates::registry::backend::*;
    use ai6::directorates::registry::quarantine::Quarantine;
    use serde_json::{Value, json};

    use crate::controls::tests::{ROLES, served_with};

    async fn post(base: &str, token: &str, path: &str, body: Value) -> reqwest::Response {
        reqwest::Client::new()
            .post(format!("{base}{path}"))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn lifting_an_all_operations_quarantine_through_the_gateway_needs_a_reason_and_is_audited_with_it()
     {
        let roles = format!(
            "{ROLES}\n[role.agent-admin]\nactions = [\"agent.configure\"]\n\n[[rule]]\n\
             subject = \"person:operator-007\"\nscope = \"config:agent\"\nrole = \"agent-admin\"\n"
        );
        let served = served_with(&roles).await;
        served
            .registry
            .quarantine_agent(&Quarantine::new("007", None, "turned", "operator", 1.0))
            .unwrap();
        let path = "/v1/user/quarantine/007/release";

        let listed: Value = reqwest::Client::new()
            .get(format!("{}/v1/user/quarantine", served.base))
            .bearer_auth(&served.operator)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(listed[0]["agent"], "007");
        assert_eq!(listed[0]["reason"], "turned");
        assert_eq!(listed[0]["missions"], json!([]));

        let denied = post(&served.base, &served.viewer, path, json!({"reason": "ok"})).await;
        assert_eq!(denied.status(), 403);
        let without = post(&served.base, &served.operator, path, json!({})).await;
        assert!(without.status().is_client_error(), "{}", without.status());
        let blank = post(
            &served.base,
            &served.operator,
            path,
            json!({"reason": "  "}),
        )
        .await;
        assert_eq!(blank.status(), 400);
        assert!(served.registry.is_quarantined("007", Some("G")).unwrap());

        let lifted = post(
            &served.base,
            &served.operator,
            path,
            json!({"reason": "cleared after review"}),
        )
        .await;
        assert_eq!(lifted.status(), 200);
        assert_eq!(lifted.json::<Value>().await.unwrap()["missions"], 0);
        assert!(!served.registry.is_quarantined("007", Some("G")).unwrap());
        let audit: Vec<_> = served
            .registry
            .list_audit(20)
            .unwrap()
            .into_iter()
            .filter(|entry| entry.action == "agent.quarantine.release")
            .collect();
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].target, "007: cleared after review");
        assert_eq!(audit[0].resource.as_deref(), Some("config:agent"));
        assert!(
            audit[0].actor.contains("operator-007"),
            "{}",
            audit[0].actor
        );

        let again = post(
            &served.base,
            &served.operator,
            path,
            json!({"reason": "again"}),
        )
        .await;
        assert_eq!(again.status(), 404);
    }
}
