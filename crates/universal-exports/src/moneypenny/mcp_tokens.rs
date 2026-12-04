//! The tool token a page gives an agent it speaks to itself.
//!
//! A person's browser may reach an agent that no relay links to the gateway (one a browser
//! provider offers). The page speaks to it and hands it Moneypenny's MCP as an `http` server with
//! a token from here: bound to one conversation of the person's, short lived, withdrawn on
//! request, and never the person's sign-in. Under it the agent is an own agent like a relay's:
//! its tools are limited to the person's rights, its changes stay proposals, and each call is
//! audited.

use ai6::wire::mcp_tokens::{McpToken, McpTokenRequest, McpTokenRevoked};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use uuid::Uuid;

use super::links::{filed, permitted, signed_in};
use super::{Assistant, Grant, PAGE_STATION, digest, is_page_grant, now};
use crate::{ApiError, Gateway};

/// Hex characters of a token's digest that name it.
const ID_LEN: usize = 32;

impl Assistant {
    /// Mints a page token for `conversation_id` when `person_id` owns it; the oldest page token
    /// of that conversation is withdrawn past `[assistant.own_agent] page_tokens`. `None` for
    /// a conversation that is not the person's.
    pub(crate) fn mint_page_token(
        &self,
        gateway: &Gateway,
        conversation_id: &str,
        person_id: &str,
    ) -> Option<McpToken> {
        let settings = self.config().own_agent.clone();
        let at = now();
        let expires_at = at + settings.page_token_ttl.0.as_secs_f64();
        let mut desk = self.desk();
        desk.store.owned(conversation_id, person_id)?;
        desk.tokens
            .retain(|_, grant| !(is_page_grant(grant) && grant.expires_at <= at));
        let mut held: Vec<(String, f64)> = desk
            .tokens
            .iter()
            .filter(|(_, grant)| is_page_grant(grant) && grant.conversation_id == conversation_id)
            .map(|(key, grant)| (key.clone(), grant.expires_at))
            .collect();
        held.sort_by(|a, b| a.1.total_cmp(&b.1));
        while !held.is_empty() && !settings.page_tokens.allows(held.len() + 1) {
            let (oldest, _) = held.remove(0);
            desk.tokens.remove(&oldest);
        }
        let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let key = digest(&token);
        let id = key[..ID_LEN].to_owned();
        desk.tokens.insert(
            key,
            Grant {
                conversation_id: conversation_id.to_owned(),
                person_id: person_id.to_owned(),
                station: format!("{PAGE_STATION}{id}"),
                expires_at,
            },
        );
        Some(McpToken {
            id,
            token,
            expires_at,
            url: format!("{}/v1/moneypenny/mcp", self.mcp_origin(gateway)),
        })
    }

    /// Withdraws the page token `id` of `person_id`; whether there was one.
    pub(crate) fn revoke_page_token(&self, person_id: &str, id: &str) -> bool {
        if id.len() != ID_LEN {
            return false;
        }
        let mut desk = self.desk();
        let key = desk
            .tokens
            .iter()
            .find(|(key, grant)| {
                key.starts_with(id) && is_page_grant(grant) && grant.person_id == person_id
            })
            .map(|(key, _)| key.clone());
        key.is_some_and(|key| desk.tokens.remove(&key).is_some())
    }
}

/// `POST /v1/user/assistant/mcp-tokens`: a token for one of the caller's conversations. Needs
/// `assistant.own_agent` on `config:assistant`, and is audited.
pub(crate) async fn mint(
    State(gateway): State<Gateway>,
    headers: axum::http::HeaderMap,
    Json(request): Json<McpTokenRequest>,
) -> Result<Response, ApiError> {
    let person = permitted(&gateway, &headers).await?;
    let assistant = gateway.assistant().ok_or_else(ApiError::unavailable)?;
    let minted = assistant
        .mint_page_token(&gateway, &request.conversation, &person.id)
        .ok_or_else(ApiError::not_found)?;
    if filed(
        &gateway,
        &person,
        "moneypenny.own_agent.token_minted",
        &format!("{} {}", request.conversation, minted.id),
    )
    .await
    .is_err()
    {
        assistant.revoke_page_token(&person.id, &minted.id);
        return Err(ApiError::internal());
    }
    Ok(([(CACHE_CONTROL, "no-store")], Json(minted)).into_response())
}

/// `DELETE /v1/user/assistant/mcp-tokens/{id}`: withdraws one of the caller's page tokens.
pub(crate) async fn revoke(
    State(gateway): State<Gateway>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let person = signed_in(&gateway, &headers).await?;
    let assistant = gateway.assistant().ok_or_else(ApiError::unavailable)?;
    if !assistant.revoke_page_token(&person.id, &id) {
        return Err(ApiError::not_found());
    }
    let audited = filed(&gateway, &person, "moneypenny.own_agent.token_revoked", &id)
        .await
        .is_ok();
    if !audited {
        eprintln!(
            "universal-exports: the revoke of page token {id} could not be audited; it stands"
        );
    }
    Ok((
        StatusCode::OK,
        [(CACHE_CONTROL, "no-store")],
        Json(McpTokenRevoked { id }),
    )
        .into_response())
}
