//! The coverage of AI6's functions by Moneypenny's tools: every route the gateway serves has a
//! tool, a proposal tool, or an exclusion with its reason, and this file is where that is
//! written down.
//!
//! The gateway's router cannot list its routes, so the test reads the router's source and takes
//! each `.route(` call's path and methods. A route added without a line here fails
//! `every_route_has_a_tool_or_a_reasoned_exclusion`, naming it; a line for a route that is gone
//! fails the same test.
//!
//! - `Tool(name)`: a tool of hers reaches the route as the person, through the gateway's own
//!   authorization and audit (a read, or a change she makes at once to her own memory or pages).
//! - `Propose(name)`: a change is only a proposal the person confirms in the app; the confirmed
//!   request is the route itself.
//! - `Exempt(reason)`: no tool, and why.

use std::collections::BTreeSet;

use super::*;

/// How a route is covered.
#[derive(Debug, Clone, Copy)]
enum Cover {
    Tool(&'static str),
    Propose(&'static str),
    Exempt(&'static str),
    /// A route whose proposal tool a later phase adds.
    Todo,
}

/// Routes under these paths have no tool, each for its reason.
const EXEMPT_PREFIXES: &[(&str, &str)] = &[
    (
        "/v1/station/",
        "the Station channel: Stations and the field runner call it with a Station credential, no person is behind it",
    ),
    (
        "/v1/auth/",
        "sign-in, second-factor enrolment and session routes: they mint or end the credential every tool runs under",
    ),
    (
        "/v1/socket/",
        "terminal and event sockets: a stream, not a request and an answer; input to a Run goes as a Mission control proposal",
    ),
    (
        "/v1/moneypenny/",
        "her own transport: the MCP endpoint these tools are served on",
    ),
    (
        "/v1/a2a",
        "the Liaison endpoint of another agent as a peer, authenticated as that peer and not as a person",
    ),
    ("/health", "liveness probe with no person and no data"),
    (
        "/v1/attach",
        "exchanges a single-use attach token for a terminal session",
    ),
];

/// Every route outside those prefixes, by method and path as the router names them.
const ROUTES: &[(&str, &str, Cover)] = &[
    ("GET", "/v1/board", Cover::Tool("board")),
    ("GET", "/v1/missions", Cover::Tool("missions")),
    ("GET", "/v1/missions/search", Cover::Tool("mission_search")),
    (
        "GET",
        "/v1/missions/{id}/products",
        Cover::Tool("mission_products"),
    ),
    (
        "GET",
        "/v1/missions/{id}/reports",
        Cover::Tool("mission_reports"),
    ),
    (
        "GET",
        "/v1/operations/{operation_id}/missions/{mission_id}",
        Cover::Tool("mission"),
    ),
    ("GET", "/v1/reports", Cover::Tool("reports")),
    ("POST", "/v1/reports", Cover::Tool("file_report")),
    (
        "GET",
        "/v1/reports/clearances",
        Cover::Tool("report_clearances"),
    ),
    ("DELETE", "/v1/reports/clearances/{subject}", Cover::Todo),
    ("PUT", "/v1/reports/clearances/{subject}", Cover::Todo),
    (
        "POST",
        "/v1/reports/import",
        Cover::Exempt(
            "uploads a file the person chose in the app; a whole document is not something to retype into a proposal",
        ),
    ),
    (
        "GET",
        "/v1/reports/sources/{key}",
        Cover::Tool("report_source"),
    ),
    ("DELETE", "/v1/reports/{id}", Cover::Tool("forget_report")),
    ("GET", "/v1/reports/{id}", Cover::Tool("read_report")),
    ("PUT", "/v1/reports/{id}", Cover::Tool("file_report")),
    ("PUT", "/v1/reports/{id}/assessment", Cover::Todo),
    ("GET", "/v1/reports/{id}/document", Cover::Tool("document")),
    ("PUT", "/v1/reports/{id}/markings", Cover::Todo),
    ("POST", "/v1/reports/{id}/reopen", Cover::Todo),
    (
        "GET",
        "/v1/reports/{id}/versions",
        Cover::Tool("report_versions"),
    ),
    ("GET", "/v1/stations", Cover::Tool("board")),
    ("GET", "/v1/user/access", Cover::Tool("access")),
    ("GET", "/v1/user/access/check", Cover::Tool("access")),
    ("PUT", "/v1/user/access/chief", Cover::Todo),
    (
        "PUT",
        "/v1/user/access/delegable",
        Cover::Propose("propose_access_change"),
    ),
    (
        "DELETE",
        "/v1/user/access/factors/{person}",
        Cover::Exempt(
            "resets a second factor, a sign-in credential; the person or an administrator does it in the app",
        ),
    ),
    (
        "DELETE",
        "/v1/user/access/roles/{role}",
        Cover::Propose("propose_access_change"),
    ),
    (
        "PUT",
        "/v1/user/access/roles/{role}",
        Cover::Propose("propose_access_change"),
    ),
    (
        "PUT",
        "/v1/user/access/rules",
        Cover::Propose("propose_access_change"),
    ),
    ("DELETE", "/v1/user/access/sign-in", Cover::Todo),
    (
        "GET",
        "/v1/user/access/sign-in",
        Cover::Tool("sign_in_policy"),
    ),
    ("PUT", "/v1/user/access/sign-in", Cover::Todo),
    ("GET", "/v1/user/accounts", Cover::Tool("accounts")),
    (
        "PUT",
        "/v1/user/accounts/{name}",
        Cover::Propose("propose_account_change"),
    ),
    (
        "GET",
        "/v1/user/accounts/{name}/pins",
        Cover::Tool("account_pins"),
    ),
    ("POST", "/v1/user/accounts/{name}/pins", Cover::Todo),
    (
        "POST",
        "/v1/user/accounts/{name}/secret",
        Cover::Propose("propose_account_change"),
    ),
    (
        "GET",
        "/v1/user/assistant/conversations",
        Cover::Exempt(
            "her own conversation records: she is inside the conversation, and the person reads and downloads them in the app",
        ),
    ),
    (
        "GET",
        "/v1/user/assistant/conversations/{id}/context",
        Cover::Exempt(
            "her own conversation records: she is inside the conversation, and the person reads and downloads them in the app",
        ),
    ),
    (
        "GET",
        "/v1/user/assistant/conversations/{id}/log",
        Cover::Exempt(
            "her own conversation records: she is inside the conversation, and the person reads and downloads them in the app",
        ),
    ),
    ("GET", "/v1/user/assistant/pools", Cover::Tool("pools")),
    (
        "POST",
        "/v1/user/assistant/pools/{pool}/{account}/clear-limit",
        Cover::Todo,
    ),
    (
        "POST",
        "/v1/user/attach-grants",
        Cover::Exempt(
            "the answer is a bearer token for a terminal attach; a credential never goes through the chat",
        ),
    ),
    ("GET", "/v1/user/attention", Cover::Tool("attention")),
    ("GET", "/v1/user/audit", Cover::Tool("audit")),
    ("GET", "/v1/user/charges", Cover::Tool("charges")),
    ("GET", "/v1/user/charges/{scope}", Cover::Tool("charges")),
    ("POST", "/v1/user/charges/{scope}/acknowledge", Cover::Todo),
    (
        "GET",
        "/v1/user/charges/{scope}/document",
        Cover::Tool("document"),
    ),
    ("POST", "/v1/user/charges/{scope}/restart", Cover::Todo),
    (
        "POST",
        "/v1/user/charges/{scope}/wake",
        Cover::Propose("propose_charge_wake"),
    ),
    (
        "GET",
        "/v1/user/compartment-form",
        Cover::Tool("record_form"),
    ),
    ("GET", "/v1/user/compartments", Cover::Tool("compartments")),
    ("DELETE", "/v1/user/compartments/{id}", Cover::Todo),
    (
        "GET",
        "/v1/user/compartments/{id}",
        Cover::Tool("compartments"),
    ),
    ("PUT", "/v1/user/compartments/{id}", Cover::Todo),
    (
        "DELETE",
        "/v1/user/compartments/{id}/covers/{resource}",
        Cover::Todo,
    ),
    (
        "PUT",
        "/v1/user/compartments/{id}/covers/{resource}",
        Cover::Todo,
    ),
    (
        "DELETE",
        "/v1/user/compartments/{id}/read-in/{subject}",
        Cover::Todo,
    ),
    (
        "PUT",
        "/v1/user/compartments/{id}/read-in/{subject}",
        Cover::Todo,
    ),
    (
        "GET",
        "/v1/user/factors",
        Cover::Exempt(
            "second-factor enrolment carries the factor secret; a sign-in credential never goes through the chat",
        ),
    ),
    (
        "POST",
        "/v1/user/factors/totp",
        Cover::Exempt(
            "second-factor enrolment carries the factor secret; a sign-in credential never goes through the chat",
        ),
    ),
    (
        "POST",
        "/v1/user/factors/totp/confirm",
        Cover::Exempt(
            "second-factor enrolment carries the factor secret; a sign-in credential never goes through the chat",
        ),
    ),
    ("GET", "/v1/user/keys", Cover::Tool("keys")),
    (
        "POST",
        "/v1/user/keys",
        Cover::Exempt(
            "the answer is the new key, a secret value shown once; a secret never goes through the chat",
        ),
    ),
    ("DELETE", "/v1/user/keys/{id}", Cover::Todo),
    ("GET", "/v1/user/models", Cover::Tool("models")),
    (
        "GET",
        "/v1/user/moneypenny",
        Cover::Exempt(
            "her own transport: the app opens her socket, and reads her commands and images",
        ),
    ),
    (
        "GET",
        "/v1/user/moneypenny/commands",
        Cover::Exempt(
            "her own transport: the app opens her socket, and reads her commands and images",
        ),
    ),
    (
        "GET",
        "/v1/user/moneypenny/images/{sha256}",
        Cover::Exempt(
            "her own transport: the app opens her socket, and reads her commands and images",
        ),
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/access",
        Cover::Tool("access"),
    ),
    (
        "DELETE",
        "/v1/user/operations/{operation_id}/access/roles/{role}",
        Cover::Propose("propose_access_change"),
    ),
    (
        "PUT",
        "/v1/user/operations/{operation_id}/access/roles/{role}",
        Cover::Propose("propose_access_change"),
    ),
    (
        "PUT",
        "/v1/user/operations/{operation_id}/access/rules",
        Cover::Propose("propose_access_change"),
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/agent-roles",
        Cover::Tool("agent_roles"),
    ),
    (
        "DELETE",
        "/v1/user/operations/{operation_id}/agent-roles/{role_id}",
        Cover::Todo,
    ),
    (
        "PUT",
        "/v1/user/operations/{operation_id}/agent-roles/{role_id}",
        Cover::Todo,
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/agents",
        Cover::Tool("agents"),
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/agents/scorecard",
        Cover::Tool("agents"),
    ),
    (
        "DELETE",
        "/v1/user/operations/{operation_id}/agents/{agent}/clearance",
        Cover::Todo,
    ),
    (
        "PUT",
        "/v1/user/operations/{operation_id}/agents/{agent}/clearance",
        Cover::Todo,
    ),
    (
        "DELETE",
        "/v1/user/operations/{operation_id}/agents/{agent}/hold",
        Cover::Todo,
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/class-authorizations",
        Cover::Tool("class_authorizations"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/class-authorizations",
        Cover::Propose("propose_class_authorization"),
    ),
    (
        "DELETE",
        "/v1/user/operations/{operation_id}/class-authorizations/{id}",
        Cover::Todo,
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/green-ink",
        Cover::Tool("green_ink"),
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/green-ink/expired",
        Cover::Tool("green_ink"),
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/green-ink/questions",
        Cover::Tool("green_ink"),
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/green-ink/rejected",
        Cover::Tool("green_ink"),
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/green-ink/sources",
        Cover::Tool("green_ink"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/green-ink/{request_id}/answer",
        Cover::Todo,
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/green-ink/{request_id}/approve",
        Cover::Todo,
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/green-ink/{request_id}/document",
        Cover::Tool("document"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/green-ink/{request_id}/rearm",
        Cover::Todo,
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/green-ink/{request_id}/reject",
        Cover::Todo,
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/green-ink/{request_id}/revoke",
        Cover::Todo,
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/green-ink/{request_id}/rework",
        Cover::Todo,
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/green-ink/{request_id}/say",
        Cover::Todo,
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/held-briefs",
        Cover::Tool("held_briefs"),
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/held-briefs/{key}/document",
        Cover::Tool("document"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/held-briefs/{key}/refuse",
        Cover::Propose("propose_held_brief_decision"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/held-briefs/{key}/release",
        Cover::Propose("propose_held_brief_decision"),
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/issue-proposals",
        Cover::Tool("issue_proposals"),
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/issue-proposals/{id}",
        Cover::Tool("issue_proposal"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/issue-proposals/{id}/approve",
        Cover::Propose("propose_issue_proposal_decision"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/issue-proposals/{id}/reject",
        Cover::Propose("propose_issue_proposal_decision"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/issues",
        Cover::Propose("propose_issue_create"),
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/mission-proposals",
        Cover::Tool("mission_proposals"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/mission-proposals/{proposal_id}/approve",
        Cover::Propose("propose_mission_proposal_decision"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/mission-proposals/{proposal_id}/reject",
        Cover::Propose("propose_mission_proposal_decision"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/missions",
        Cover::Propose("propose_mission"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/actions",
        Cover::Propose("propose_mission_control"),
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/actions/{control_id}",
        Cover::Tool("mission_control_status"),
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/brief",
        Cover::Tool("document"),
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/ledger",
        Cover::Todo,
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/issues",
        Cover::Tool("mission"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/issues",
        Cover::Propose("propose_issue_link"),
    ),
    (
        "DELETE",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/issues/{reference}",
        Cover::Todo,
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/issues/{reference}/accept",
        Cover::Todo,
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/issues/{reference}/comments",
        Cover::Propose("propose_issue_comment"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/issues/{reference}/update",
        Cover::Propose("propose_issue_update"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/probe",
        Cover::Todo,
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/rename",
        Cover::Todo,
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/reviews",
        Cover::Tool("mission_reviews"),
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/reviews/document",
        Cover::Tool("document"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/reviews/{gate}/overrule",
        Cover::Todo,
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/runs/{run_id}/document",
        Cover::Exempt("returns the report the Mission read already carries"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/settle",
        Cover::Todo,
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/verdict",
        Cover::Todo,
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/verify",
        Cover::Todo,
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/withdraw",
        Cover::Todo,
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/placement-preview",
        Cover::Tool("placement_preview"),
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/pools",
        Cover::Tool("pools"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/pools/{pool}/{account}/clear-limit",
        Cover::Todo,
    ),
    (
        "DELETE",
        "/v1/user/operations/{operation_id}/pools/{pool}/{account}/login",
        Cover::Todo,
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/pools/{pool}/{account}/login/stations",
        Cover::Todo,
    ),
    (
        "DELETE",
        "/v1/user/operations/{operation_id}/pools/{pool}/{account}/login/stations/{station}",
        Cover::Todo,
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/pools/{pool}/{account}/usage",
        Cover::Todo,
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/quarantine",
        Cover::Tool("quarantines"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/quarantine/{agent_id}",
        Cover::Todo,
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/quarantine/{agent_id}/release",
        Cover::Todo,
    ),
    ("GET", "/v1/user/quarantine", Cover::Todo),
    (
        "POST",
        "/v1/user/quarantine/{agent_id}/release",
        Cover::Todo,
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/runs/{run_id}/context",
        Cover::Tool("run_context"),
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/sleepers",
        Cover::Tool("sleepers"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/sleepers/{name}/authorize",
        Cover::Todo,
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/sleepers/{name}/disable",
        Cover::Todo,
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/sleepers/{name}/enable",
        Cover::Todo,
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/sleepers/{name}/fire",
        Cover::Todo,
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/sleepers/{name}/revoke",
        Cover::Todo,
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/source-item",
        Cover::Tool("source_item"),
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/source-items",
        Cover::Tool("source_items"),
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/timeline",
        Cover::Tool("timeline"),
    ),
    ("GET", "/v1/user/pages", Cover::Tool("pages")),
    (
        "DELETE",
        "/v1/user/pages/{id}",
        Cover::Tool("unpublish_page"),
    ),
    (
        "POST",
        "/v1/user/pages/{id}/open",
        Cover::Exempt(
            "the answer is a sign-in hand-off token for the page; a credential never goes through the chat",
        ),
    ),
    (
        "PUT",
        "/v1/user/pages/{id}/public",
        Cover::Exempt(
            "who may open a page, and a public link, is a disclosure the person chooses in the app; her page tools publish and unpublish only",
        ),
    ),
    (
        "POST",
        "/v1/user/pages/{id}/remember",
        Cover::Exempt(
            "who may open a page, and a public link, is a disclosure the person chooses in the app; her page tools publish and unpublish only",
        ),
    ),
    (
        "PUT",
        "/v1/user/pages/{id}/shares",
        Cover::Exempt(
            "who may open a page, and a public link, is a disclosure the person chooses in the app; her page tools publish and unpublish only",
        ),
    ),
    ("GET", "/v1/user/principals", Cover::Tool("principals")),
    ("POST", "/v1/user/principals", Cover::Tool("principals")),
    ("GET", "/v1/user/profile", Cover::Tool("profile")),
    ("GET", "/v1/user/providers", Cover::Tool("providers")),
    ("GET", "/v1/user/reports/unassessed", Cover::Tool("reports")),
    ("GET", "/v1/user/resources", Cover::Tool("resources")),
    ("POST", "/v1/user/resources/apply", Cover::Todo),
    (
        "GET",
        "/v1/user/roster/operation/{id}/effective",
        Cover::Tool("roster_effective"),
    ),
    ("GET", "/v1/user/roster/{kind}", Cover::Tool("roster")),
    ("DELETE", "/v1/user/roster/{kind}/schema", Cover::Todo),
    (
        "GET",
        "/v1/user/roster/{kind}/schema",
        Cover::Tool("record_form"),
    ),
    ("PUT", "/v1/user/roster/{kind}/schema", Cover::Todo),
    (
        "DELETE",
        "/v1/user/roster/{kind}/{key}",
        Cover::Propose("propose_roster_removal"),
    ),
    (
        "PUT",
        "/v1/user/roster/{kind}/{key}",
        Cover::Propose("propose_roster_edit"),
    ),
    (
        "GET",
        "/v1/user/secrets",
        Cover::Exempt("a secret value reaches work through its own API, never the chat"),
    ),
    (
        "POST",
        "/v1/user/secrets/requests",
        Cover::Exempt("a secret value reaches work through its own API, never the chat"),
    ),
    (
        "GET",
        "/v1/user/secrets/requests/{id}",
        Cover::Exempt("a secret value reaches work through its own API, never the chat"),
    ),
    (
        "GET",
        "/v1/user/stations/{station_id}/libraries",
        Cover::Tool("libraries"),
    ),
    (
        "POST",
        "/v1/user/stations/{station_id}/libraries/approve",
        Cover::Todo,
    ),
    (
        "GET",
        "/v1/user/stations/{station_id}/providers",
        Cover::Tool("providers"),
    ),
    ("GET", "/v1/user/overlays", Cover::Tool("overlays")),
    (
        "POST",
        "/v1/user/mcp/{name}/tools",
        Cover::Exempt(
            "starts a configured MCP server on a Station and is audited: the Quartermaster's own \
             button in the app, not a read",
        ),
    ),
    (
        "GET",
        "/v1/user/stations/{station_id}/settings",
        Cover::Tool("station_settings"),
    ),
    (
        "PUT",
        "/v1/user/stations/{station_id}/settings",
        Cover::Propose("propose_station_settings"),
    ),
];

/// Names a route's path may be written as, with their values.
type Constants = &'static [(&'static str, &'static str)];

/// Where the gateway's own routes are written, and the constants they name.
const SOURCES: &[(&str, &str, Constants)] = &[
    ("lib.rs", include_str!("../../lib.rs"), &[]),
    (
        "liaison/http.rs",
        include_str!("../../liaison/http.rs"),
        &[("PATH", "/v1/a2a")],
    ),
];

/// Every `(METHOD, path)` the `.route(` calls of `source` register; a path that is a constant
/// takes its value from `constants`.
fn routes_of(source: &str, constants: &[(&str, &str)]) -> BTreeSet<(String, String)> {
    const METHODS: [&str; 5] = ["get", "post", "put", "delete", "patch"];
    let mut found = BTreeSet::new();
    let mut from = 0;
    while let Some(at) = source[from..].find(".route(") {
        let start = from + at + ".route(".len();
        let (mut depth, mut quoted, mut end) = (1_usize, false, source.len());
        for (offset, character) in source[start..].char_indices() {
            match character {
                '"' => quoted = !quoted,
                '(' if !quoted => depth += 1,
                ')' if !quoted => {
                    depth -= 1;
                    if depth == 0 {
                        end = start + offset;
                        break;
                    }
                }
                _ => {}
            }
        }
        from = end;
        let call = source[start..end].trim_start();
        let Some(comma) = call.find(',') else {
            continue;
        };
        let first = call[..comma].trim();
        let path = match first
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
        {
            Some(path) => path.to_owned(),
            None => match constants.iter().find(|(name, _)| *name == first) {
                Some((_, value)) => (*value).to_owned(),
                None => panic!("the route {first:?} is neither a string nor a known constant"),
            },
        };
        let handlers = &call[comma + 1..];
        for method in METHODS {
            let word = format!("{method}(");
            for (index, _) in handlers.match_indices(&word) {
                let before = handlers[..index].chars().next_back();
                if before.is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_')) {
                    found.insert((method.to_ascii_uppercase(), path.clone()));
                }
            }
        }
    }
    found
}

fn served_routes() -> BTreeSet<(String, String)> {
    SOURCES
        .iter()
        .flat_map(|(_, source, constants)| routes_of(source, constants))
        .collect()
}

fn exempt_by_prefix(path: &str) -> Option<&'static str> {
    EXEMPT_PREFIXES
        .iter()
        .find(|(prefix, _)| path == prefix.trim_end_matches('/') || path.starts_with(prefix))
        .map(|(_, reason)| *reason)
}

/// The names of the tools `tools/list` offers.
fn listed_names() -> BTreeSet<String> {
    super::super::mcp::listed(&views::ViewLimits::default())["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn every_route_has_a_tool_or_a_reasoned_exclusion() {
    let served = served_routes();
    let table: BTreeSet<(String, String)> = ROUTES
        .iter()
        .map(|(method, path, _)| ((*method).to_owned(), (*path).to_owned()))
        .collect();
    assert_eq!(table.len(), ROUTES.len(), "a route is listed twice");
    let uncovered: Vec<String> = served
        .iter()
        .filter(|(_, path)| exempt_by_prefix(path).is_none())
        .filter(|route| !table.contains(*route))
        .map(|(method, path)| format!("{method} {path}"))
        .collect();
    assert!(
        uncovered.is_empty(),
        "no tool and no exclusion for: {uncovered:?}; add a tool, or a line to ROUTES with its reason"
    );
    let stale: Vec<String> = table
        .iter()
        .filter(|route| !served.contains(*route))
        .map(|(method, path)| format!("{method} {path}"))
        .collect();
    assert!(
        stale.is_empty(),
        "ROUTES lists routes that are gone: {stale:?}"
    );
    let by_prefix: Vec<&str> = table
        .iter()
        .map(|(_, path)| path.as_str())
        .filter(|path| exempt_by_prefix(path).is_some())
        .collect();
    assert!(
        by_prefix.is_empty(),
        "already excluded by prefix, drop from ROUTES: {by_prefix:?}"
    );
}

#[test]
fn every_covering_tool_exists_and_every_exclusion_has_a_reason() {
    let names = listed_names();
    for (method, path, cover) in ROUTES {
        match cover {
            Cover::Tool(name) => assert!(
                names.contains(*name),
                "{method} {path}: there is no tool {name}"
            ),
            Cover::Propose(name) => {
                assert!(
                    names.contains(*name) && name.starts_with("propose_"),
                    "{method} {path}: there is no proposal tool {name}"
                );
                assert_ne!(*method, "GET", "{path}: a read is a tool, not a proposal");
            }
            Cover::Exempt(reason) => assert!(
                reason.split_whitespace().count() >= 5,
                "{method} {path}: say why"
            ),
            Cover::Todo => {}
        }
    }
    for (prefix, reason) in EXEMPT_PREFIXES {
        assert!(reason.split_whitespace().count() >= 5, "{prefix}: say why");
    }
}

#[test]
fn the_extractor_reads_chained_methods_constants_and_nested_calls() {
    let source = r#"
        Router::new()
            .route("/a", get(a))
            .route("/b/{id}", axum::routing::put(b).delete(c).layer(limit(1)))
            .route(
                "/c",
                get(widget(1)).post(d),
            )
            .route(PATH, post(rpc))
    "#;
    let found: Vec<String> = routes_of(source, &[("PATH", "/p")])
        .into_iter()
        .map(|(method, path)| format!("{method} {path}"))
        .collect();
    assert_eq!(
        found,
        [
            "GET /a",
            "GET /c",
            "POST /c",
            "POST /p",
            "DELETE /b/{id}",
            "PUT /b/{id}"
        ]
        .iter()
        .map(|route| (*route).to_owned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>()
    );
}

/// The inventory, printed with `--nocapture`.
#[test]
fn the_inventory_counts() {
    let (mut tools, mut proposals, mut exempt, mut todo) = (0, 0, 0, 0);
    for (_, _, cover) in ROUTES {
        match cover {
            Cover::Tool(_) => tools += 1,
            Cover::Propose(_) => proposals += 1,
            Cover::Exempt(_) => exempt += 1,
            Cover::Todo => todo += 1,
        }
    }
    let listed = super::super::mcp::listed(&views::ViewLimits::default());
    let bytes = serde_json::to_string(&listed).unwrap().len();
    for tool in listed["tools"].as_array().unwrap() {
        eprintln!(
            "tool {} {}",
            tool["name"].as_str().unwrap(),
            serde_json::to_string(tool).unwrap().len()
        );
    }
    eprintln!(
        "coverage: {} routes served, {} excluded by prefix, {} in the table: {tools} by a tool, \
         {proposals} by a proposal, {exempt} excluded, {todo} to do; tools/list is {} tools, {bytes} bytes",
        served_routes().len(),
        served_routes()
            .iter()
            .filter(|(_, path)| exempt_by_prefix(path).is_some())
            .count(),
        ROUTES.len(),
        listed["tools"].as_array().unwrap().len(),
    );
}

#[tokio::test]
async fn a_read_tool_is_refused_to_a_person_lacking_what_its_route_needs() {
    let served = served(AssistantConfig::default()).await;
    let (_app, job) = accepted(&served, &served.viewer, "Read it all.").await;
    let cases = [
        ("accounts", json!({})),
        ("account_pins", json!({"name": "ann"})),
        ("sign_in_policy", json!({})),
        ("models", json!({})),
        ("libraries", json!({"station_id": "hq"})),
        ("principals", json!({"q": "a"})),
        ("roster_effective", json!({"operation_id": "G"})),
        ("report_clearances", json!({})),
        ("run_context", json!({"operation_id": "G", "run_id": "r1"})),
        ("agents", json!({"operation_id": "G", "scorecard": true})),
    ];
    for (name, input) in cases {
        let refused = call_tool(&served, &job.mcp_token, name, input).await;
        assert_eq!(refused["isError"], true, "{name}: {refused}");
        let text = refused["content"][0]["text"].as_str().unwrap();
        assert!(
            text.starts_with("Refused: AI6's access policy"),
            "{name}: {text}"
        );
    }
}

#[tokio::test]
async fn the_new_reads_reach_what_the_person_may_read() {
    let served = served(AssistantConfig::default()).await;
    let (_app, job) = accepted(&served, &served.operator, "Search.").await;
    for (name, input) in [
        ("mission_search", json!({"operation_id": "G"})),
        (
            "mission_reviews",
            json!({"operation_id": "G", "mission_id": "mission-g"}),
        ),
        (
            "document",
            json!({"of": "brief", "operation_id": "G", "mission_id": "mission-g"}),
        ),
    ] {
        let read = call_tool(&served, &job.mcp_token, name, input).await;
        assert_eq!(read["isError"], false, "{name}: {read}");
        let text = read["content"][0]["text"].as_str().unwrap();
        assert!(
            text.starts_with(&format!("<ai6-data tool=\"{name}\">")),
            "{name}"
        );
    }
}
