//! The signed-in person's Outer Office settings. Account administrators can name another
//! person explicitly. API keys carry narrower grants and cannot use this sign-in surface.

use ai6::directorates::registry::oo_preferences::OoPreferences;
use ai6::wire::OpaqueJson;
use ai6::{CONFIG_ACCOUNTS, Person};
use axum::Json;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, header::CACHE_CONTROL};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

use crate::{ApiError, Gateway, authorize_resource_action, bearer, resolve_signed_in, roster};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Target {
    person_id: Option<String>,
}

async fn owner(
    gateway: &Gateway,
    headers: &HeaderMap,
    target: Target,
) -> Result<(Person, String), ApiError> {
    let actor = resolve_signed_in(gateway, bearer(headers)?).await?;
    let owner = target.person_id.unwrap_or_else(|| actor.id.clone());
    if owner != actor.id {
        authorize_resource_action(
            gateway,
            actor.clone(),
            CONFIG_ACCOUNTS.to_owned(),
            "account.manage",
        )
        .await?;
        if owner.trim().is_empty()
            || owner.chars().any(char::is_control)
            || !gateway
                .config
                .unex()
                .text
                .access_name_bytes
                .allows(owner.len())
        {
            return Err(ApiError::invalid("name a person ID".to_owned()));
        }
    }
    Ok((actor, owner))
}

/// What both routes answer: the person's settings, `null` before they saved any.
#[derive(Serialize)]
struct Saved {
    /// The `[oo]` keys the person set, as they set them: a definition [`OoPreferences`] checks
    /// against the deployment's settings and keeps whole so new settings take their defaults.
    settings: Option<OpaqueJson>,
}

fn response(preferences: Option<OoPreferences>) -> Response {
    let settings =
        preferences.and_then(|preferences| OpaqueJson::capture(preferences.into_json()).ok());
    ([(CACHE_CONTROL, "no-store")], Json(Saved { settings })).into_response()
}

pub(crate) async fn read(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Query(target): Query<Target>,
) -> Result<Response, ApiError> {
    let (_, owner) = owner(&gateway, &headers, target).await?;
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    let preferences = tokio::task::spawn_blocking(move || registry.oo_preferences(&owner))
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| ApiError::internal())?;
    Ok(response(preferences))
}

pub(crate) async fn write(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Query(target): Query<Target>,
    Json(definition): Json<OpaqueJson>,
) -> Result<Response, ApiError> {
    let (actor, owner) = owner(&gateway, &headers, target).await?;
    let definition = definition
        .decode()
        .map_err(|error| ApiError::invalid(error.to_string()))?;
    let preferences = OoPreferences::from_json(definition).map_err(ApiError::invalid)?;
    let registry = gateway.registry.clone().ok_or_else(ApiError::unavailable)?;
    roster::audit(
        &gateway,
        &actor,
        CONFIG_ACCOUNTS,
        "oo_preferences.write_requested",
        &owner,
    )
    .await?;
    let saved = tokio::task::spawn_blocking(move || {
        registry.put_oo_preferences(&owner, &preferences)?;
        Ok::<_, std::io::Error>(preferences)
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(|_| ApiError::internal())?;
    Ok(response(Some(saved)))
}
