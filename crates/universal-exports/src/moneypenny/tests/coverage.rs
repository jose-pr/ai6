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

use super::super::actions::{ROUTE_DECIDES, Scope};
use super::*;

/// How a route is covered.
#[derive(Debug, Clone, Copy)]
enum Cover {
    Tool(&'static str),
    Propose(&'static str),
    Exempt(&'static str),
}

/// Routes under these paths have no tool, each for its reason.
const EXEMPT_PREFIXES: &[(&str, &str)] = &[
    (
        "/v1/station/",
        "the Station channel: Stations and the field runner call it with a Station credential, no person is behind it",
    ),
    (
        "/v1/links/",
        "the links Stations hold to the gateway: the key a Station enrolled proves each, no person is behind it",
    ),
    (
        "/v1/auth/",
        "sign-in, second-factor enrolment and session routes: they mint or end the credential every tool runs under",
    ),
    (
        "/v1/socket/",
        "browser links, terminal and event streams; input to a Run goes as a Mission control proposal",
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
    ("GET", "/v1/runs/{run_id}", Cover::Tool("run")),
    ("GET", "/v1/reports", Cover::Tool("reports")),
    ("POST", "/v1/reports", Cover::Tool("file_report")),
    (
        "GET",
        "/v1/reports/clearances",
        Cover::Tool("report_clearances"),
    ),
    (
        "DELETE",
        "/v1/reports/clearances/{subject}",
        Cover::Propose("propose_report_change"),
    ),
    (
        "PUT",
        "/v1/reports/clearances/{subject}",
        Cover::Propose("propose_report_change"),
    ),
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
    (
        "PUT",
        "/v1/reports/{id}/assessment",
        Cover::Propose("propose_report_change"),
    ),
    ("GET", "/v1/reports/{id}/document", Cover::Tool("document")),
    (
        "PUT",
        "/v1/reports/{id}/markings",
        Cover::Propose("propose_report_change"),
    ),
    (
        "POST",
        "/v1/reports/{id}/reopen",
        Cover::Propose("propose_report_change"),
    ),
    (
        "GET",
        "/v1/reports/{id}/versions",
        Cover::Tool("report_versions"),
    ),
    ("GET", "/v1/stations", Cover::Tool("board")),
    (
        "GET",
        "/v1/assistant/agent-link",
        Cover::Exempt(
            "a relay's own transport: a key proved in-band authenticates it, and no person's request is behind it",
        ),
    ),
    (
        "GET",
        "/v1/user/assistant/agent-links",
        Cover::Tool("agent_links"),
    ),
    (
        "POST",
        "/v1/user/assistant/agent-links",
        Cover::Exempt(
            "the code is a credential: it binds a relay to the person once, so it is shown in the app and never passes through a conversation",
        ),
    ),
    (
        "POST",
        "/v1/user/assistant/mcp-tokens",
        Cover::Exempt(
            "the token is a credential the person's page hands an agent it speaks to itself, so it is made in the app and never passes through a conversation",
        ),
    ),
    (
        "DELETE",
        "/v1/user/assistant/mcp-tokens/{id}",
        Cover::Exempt("withdraws the page's own token with the session it was made for"),
    ),
    (
        "DELETE",
        "/v1/user/assistant/agent-links/{id}",
        Cover::Propose("propose_agent_link_revoke"),
    ),
    (
        "POST",
        "/v1/user/assistant/agent-links/{id}/confirm",
        Cover::Propose("propose_agent_link_accept"),
    ),
    ("GET", "/v1/user/access", Cover::Tool("access")),
    (
        "GET",
        "/v1/user/access/forms/{kind}",
        Cover::Exempt("form metadata for Outer Office's access editor"),
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/access/forms/{kind}",
        Cover::Exempt("form metadata for Outer Office's Operation access editor"),
    ),
    (
        "GET",
        "/v1/user/account-forms/{kind}",
        Cover::Exempt("form metadata for Outer Office's account dialogs"),
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/agent-role-form",
        Cover::Exempt("form metadata for Outer Office's Agent role editor"),
    ),
    ("GET", "/v1/user/access/check", Cover::Tool("access")),
    (
        "PUT",
        "/v1/user/access/chief",
        Cover::Propose("propose_access_change"),
    ),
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
    (
        "DELETE",
        "/v1/user/access/sign-in",
        Cover::Exempt(
            "the conditions of sign-in are the same class of credential as a second factor; the person sets the policy in the app",
        ),
    ),
    (
        "GET",
        "/v1/user/access/sign-in",
        Cover::Tool("sign_in_policy"),
    ),
    (
        "PUT",
        "/v1/user/access/sign-in",
        Cover::Exempt(
            "the conditions of sign-in are the same class of credential as a second factor; the person sets the policy in the app",
        ),
    ),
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
    (
        "POST",
        "/v1/user/accounts/{name}/pins",
        Cover::Exempt("a sign-in credential; the person adds it in the app"),
    ),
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
    (
        "GET",
        "/v1/user/assistant/conversations/{id}/transcript",
        Cover::Exempt(
            "her own conversation records: she is inside the conversation, and the person reads and downloads them in the app",
        ),
    ),
    ("GET", "/v1/user/assistant/pools", Cover::Tool("pools")),
    (
        "POST",
        "/v1/user/assistant/pools/{pool}/{account}/clear-limit",
        Cover::Propose("propose_pool_change"),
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
    (
        "POST",
        "/v1/user/charges/{scope}/acknowledge",
        Cover::Propose("propose_charge_change"),
    ),
    (
        "GET",
        "/v1/user/charges/{scope}/document",
        Cover::Tool("document"),
    ),
    (
        "POST",
        "/v1/user/charges/{scope}/restart",
        Cover::Propose("propose_charge_change"),
    ),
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
    (
        "DELETE",
        "/v1/user/compartments/{id}",
        Cover::Propose("propose_compartment_change"),
    ),
    (
        "GET",
        "/v1/user/compartments/{id}",
        Cover::Tool("compartments"),
    ),
    (
        "PUT",
        "/v1/user/compartments/{id}",
        Cover::Propose("propose_compartment_change"),
    ),
    (
        "DELETE",
        "/v1/user/compartments/{id}/covers/{resource}",
        Cover::Propose("propose_compartment_change"),
    ),
    (
        "PUT",
        "/v1/user/compartments/{id}/covers/{resource}",
        Cover::Propose("propose_compartment_change"),
    ),
    (
        "DELETE",
        "/v1/user/compartments/{id}/read-in/{subject}",
        Cover::Propose("propose_compartment_change"),
    ),
    (
        "PUT",
        "/v1/user/compartments/{id}/read-in/{subject}",
        Cover::Propose("propose_compartment_change"),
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
    (
        "DELETE",
        "/v1/user/keys/{id}",
        Cover::Propose("propose_key_revoke"),
    ),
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
        Cover::Propose("propose_agent_change"),
    ),
    (
        "PUT",
        "/v1/user/operations/{operation_id}/agent-roles/{role_id}",
        Cover::Propose("propose_agent_change"),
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
        "GET",
        "/v1/user/operations/{operation_id}/trial-suites",
        Cover::Exempt("an operator reads suites with ai6ctl; Moneypenny has no use for them"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/trial-suites",
        Cover::Exempt("registering a suite is an operator action through ai6ctl"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/trials",
        Cover::Exempt("a trial spends model turns, so no assistant queues one"),
    ),
    (
        "DELETE",
        "/v1/user/operations/{operation_id}/agents/{agent}/clearance",
        Cover::Propose("propose_agent_change"),
    ),
    (
        "PUT",
        "/v1/user/operations/{operation_id}/agents/{agent}/clearance",
        Cover::Propose("propose_agent_change"),
    ),
    (
        "DELETE",
        "/v1/user/operations/{operation_id}/agents/{agent}/hold",
        Cover::Propose("propose_agent_change"),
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
        Cover::Propose("propose_class_authorization_revoke"),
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
        Cover::Propose("propose_green_ink"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/green-ink/{request_id}/approve",
        Cover::Propose("propose_green_ink"),
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/green-ink/{request_id}/document",
        Cover::Tool("document"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/green-ink/{request_id}/rearm",
        Cover::Propose("propose_green_ink"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/green-ink/{request_id}/reject",
        Cover::Propose("propose_green_ink"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/green-ink/{request_id}/revoke",
        Cover::Propose("propose_green_ink"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/green-ink/{request_id}/rework",
        Cover::Propose("propose_green_ink"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/green-ink/{request_id}/say",
        Cover::Propose("propose_green_ink"),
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
        "/v1/user/operations/{operation_id}/missions/backfill",
        Cover::Propose("propose_mission_backfill"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/missions/delete",
        Cover::Propose("propose_mission_delete"),
    ),
    (
        "DELETE",
        "/v1/user/operations/{operation_id}/missions/{mission_id}",
        Cover::Propose("propose_mission_delete"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/missions/purge",
        Cover::Exempt(
            "the by-hand run of the Operation's own retention, which the Station runs by itself; a person asking her to delete Missions gets propose_mission_delete, whose card lists each one",
        ),
    ),
    (
        "DELETE",
        "/v1/user/runs/{run_id}",
        Cover::Propose("propose_run_delete"),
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
        Cover::Tool("mission_ledger"),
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
        Cover::Propose("propose_issue_link"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/issues/{reference}/accept",
        Cover::Propose("propose_issue_link"),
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
        Cover::Propose("propose_mission_decision"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/rename",
        Cover::Propose("propose_mission_decision"),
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
        Cover::Propose("propose_mission_decision"),
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/runs/{run_id}/document",
        Cover::Exempt("returns the report the Mission read already carries"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/settle",
        Cover::Propose("propose_mission_decision"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/verdict",
        Cover::Propose("propose_mission_decision"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/verify",
        Cover::Propose("propose_mission_decision"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/missions/{mission_id}/withdraw",
        Cover::Propose("propose_mission_decision"),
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
        Cover::Propose("propose_pool_change"),
    ),
    (
        "DELETE",
        "/v1/user/operations/{operation_id}/pools/{pool}/{account}/login",
        Cover::Propose("propose_pool_change"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/pools/{pool}/{account}/login/stations",
        Cover::Propose("propose_pool_change"),
    ),
    (
        "DELETE",
        "/v1/user/operations/{operation_id}/pools/{pool}/{account}/login/stations/{station}",
        Cover::Propose("propose_pool_change"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/pools/{pool}/{account}/usage",
        Cover::Propose("propose_pool_change"),
    ),
    (
        "GET",
        "/v1/user/operations/{operation_id}/quarantine",
        Cover::Tool("quarantines"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/quarantine/{agent_id}",
        Cover::Propose("propose_agent_change"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/quarantine/{agent_id}/release",
        Cover::Propose("propose_agent_change"),
    ),
    ("GET", "/v1/user/quarantine", Cover::Tool("quarantines")),
    (
        "POST",
        "/v1/user/quarantine/{agent_id}/release",
        Cover::Propose("propose_agent_change"),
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
        Cover::Propose("propose_sleeper"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/sleepers/{name}/disable",
        Cover::Propose("propose_sleeper"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/sleepers/{name}/enable",
        Cover::Propose("propose_sleeper"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/sleepers/{name}/fire",
        Cover::Propose("propose_sleeper"),
    ),
    (
        "POST",
        "/v1/user/operations/{operation_id}/sleepers/{name}/revoke",
        Cover::Propose("propose_sleeper"),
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
        "GET",
        "/v1/user/pages/{id}/feeds/{name}",
        Cover::Exempt(
            "the app reads a live report's feed as the person who has it open, on the code of a page's feed; her tools read the same data directly",
        ),
    ),
    (
        "POST",
        "/v1/user/pages/{id}/feeds/allow",
        Cover::Exempt(
            "letting a shared report's feeds read the person's own data is the person's choice in the app, as a browser page asks it; never a step of hers",
        ),
    ),
    (
        "GET",
        "/v1/user/pages/{id}/surface",
        Cover::Exempt(
            "the app draws a live report from it; her page tools publish one and the person opens it from its card",
        ),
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
        "POST",
        "/v1/user/pages/{id}/replacement",
        Cover::Exempt(
            "confirms the replacement of a shared or public page that publish_page held as a proposal; only the person's Confirm reaches it",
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
    (
        "GET",
        "/v1/user/oo-preferences",
        Cover::Tool("oo_preferences"),
    ),
    (
        "PUT",
        "/v1/user/oo-preferences",
        Cover::Propose("propose_oo_preferences"),
    ),
    ("GET", "/v1/user/providers", Cover::Tool("providers")),
    ("GET", "/v1/user/reports/unassessed", Cover::Tool("reports")),
    ("GET", "/v1/user/resources", Cover::Tool("resources")),
    (
        "POST",
        "/v1/user/resources/apply",
        Cover::Propose("propose_resources_apply"),
    ),
    (
        "GET",
        "/v1/user/roster/operation/{id}/effective",
        Cover::Tool("roster_effective"),
    ),
    ("GET", "/v1/user/roster/{kind}", Cover::Tool("roster")),
    (
        "DELETE",
        "/v1/user/roster/{kind}/schema",
        Cover::Propose("propose_roster_removal"),
    ),
    (
        "GET",
        "/v1/user/roster/{kind}/schema",
        Cover::Tool("record_form"),
    ),
    (
        "PUT",
        "/v1/user/roster/{kind}/schema",
        Cover::Propose("propose_roster_edit"),
    ),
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
        "/v1/user/secret-prompts/device",
        Cover::Exempt("a device proves it holds its own key; the chat holds no device key"),
    ),
    (
        "POST",
        "/v1/user/secret-prompts/device",
        Cover::Exempt("a device proves it holds its own key; the chat holds no device key"),
    ),
    (
        "GET",
        "/v1/user/secret-prompts",
        Cover::Exempt(
            "a person answers an Agent's secret prompt on their own device, which holds the key; the chat holds none and sees no value",
        ),
    ),
    (
        "GET",
        "/v1/user/runs/{run_id}/secret-prompts",
        Cover::Exempt(
            "a person answers an Agent's secret prompt on their own device, which holds the key; the chat holds none and sees no value",
        ),
    ),
    (
        "POST",
        "/v1/user/runs/{run_id}/secret-prompts/claim",
        Cover::Exempt(
            "a person answers an Agent's secret prompt on their own device, which holds the key; the chat holds none and sees no value",
        ),
    ),
    (
        "POST",
        "/v1/user/runs/{run_id}/secret-prompts/release",
        Cover::Exempt(
            "a person answers an Agent's secret prompt on their own device, which holds the key; the chat holds none and sees no value",
        ),
    ),
    (
        "POST",
        "/v1/user/runs/{run_id}/secret-prompts/{request_id}/answer",
        Cover::Exempt(
            "a person answers an Agent's secret prompt on their own device, which holds the key; the chat holds none and sees no value",
        ),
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
        Cover::Propose("propose_library_approval"),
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
        Cover::Propose("propose_mcp_tools"),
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
    (
        "DELETE",
        "/v1/user/stations/{station_id}/link",
        Cover::Exempt(
            "it ends a Station's links at once; an operator removes the enrolment with `ai6ctl stations unlink`",
        ),
    ),
    (
        "GET",
        "/v1/user/stations/pairing",
        Cover::Tool("station_pairing"),
    ),
    (
        "POST",
        "/v1/user/stations/pairing/invite",
        Cover::Exempt("enrollment invitation secrets are credentials; they never go through chat"),
    ),
    (
        "POST",
        "/v1/user/stations/pairing/pin",
        Cover::Exempt("enrollment PINs are credentials; they never go through chat"),
    ),
    (
        "DELETE",
        "/v1/user/stations/pairing/pin",
        Cover::Propose("propose_station_pairing"),
    ),
    (
        "POST",
        "/v1/user/stations/pairing/submit",
        Cover::Exempt("submitted enrollment PINs are credentials; they never go through chat"),
    ),
    (
        "POST",
        "/v1/user/stations/pairing/devices/inspect",
        Cover::Exempt("device-flow user codes are enrollment credentials"),
    ),
    (
        "POST",
        "/v1/user/stations/pairing/devices/approve",
        Cover::Exempt("device-flow user codes are enrollment credentials"),
    ),
    (
        "POST",
        "/v1/user/stations/pairing/devices/deny",
        Cover::Exempt("device-flow user codes are enrollment credentials"),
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
    super::super::mcp::listed(&views::ViewLimits::default())
        .tools
        .into_iter()
        .map(|tool| tool.name)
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
    let (mut tools, mut proposals, mut exempt) = (0, 0, 0);
    for (_, _, cover) in ROUTES {
        match cover {
            Cover::Tool(_) => tools += 1,
            Cover::Propose(_) => proposals += 1,
            Cover::Exempt(_) => exempt += 1,
        }
    }
    let listed =
        serde_json::to_value(super::super::mcp::listed(&views::ViewLimits::default())).unwrap();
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
         {proposals} by a proposal, {exempt} excluded; tools/list is {} tools, {bytes} bytes",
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
        ("station_pairing", json!({"station_id": "hq"})),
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

/// A proposal tool's draft for an input: the exact request, where the person needs the action,
/// and the action.
type DraftCase = (
    &'static str,
    Value,
    &'static str,
    &'static str,
    Scope,
    &'static str,
);

fn drafts() -> Vec<DraftCase> {
    let on = |operation: &str| Scope::Operation(operation.to_owned());
    let at = |resource: &str| Scope::Resource(resource.to_owned());
    vec![
        (
            "propose_agent_change",
            json!({"operation_id": "G", "change": "lift_hold", "agent": "007", "handler": "claude"}),
            "DELETE",
            "/v1/user/operations/G/agents/007/hold?handler=claude",
            on("G"),
            "agent.configure",
        ),
        (
            "propose_agent_change",
            json!({"operation_id": "G", "change": "lower_clearance", "agent": "007",
                   "clearance": "desk", "reason": "r", "expires_in_secs": 60}),
            "PUT",
            "/v1/user/operations/G/agents/007/clearance",
            on("G"),
            "agent.configure",
        ),
        (
            "propose_agent_change",
            json!({"operation_id": "G", "change": "quarantine", "agent": "007", "reason": "r"}),
            "POST",
            "/v1/user/operations/G/quarantine/007",
            on("G"),
            "agent.configure",
        ),
        (
            "propose_agent_change",
            json!({"operation_id": "G", "change": "release_quarantine", "agent": "007",
                   "reason": "cleared"}),
            "POST",
            "/v1/user/operations/G/quarantine/007/release",
            on("G"),
            "agent.configure",
        ),
        (
            "propose_agent_change",
            json!({"change": "release_quarantine_everywhere", "agent": "007", "reason": "cleared"}),
            "POST",
            "/v1/user/quarantine/007/release",
            at("config:agent"),
            "agent.configure",
        ),
        (
            "propose_charge_change",
            json!({"scope": "operation:G", "change": "restart"}),
            "POST",
            "/v1/user/charges/operation%3AG/restart",
            on("G"),
            "mission.control",
        ),
        (
            "propose_class_authorization_revoke",
            json!({"operation_id": "G", "id": "c1"}),
            "DELETE",
            "/v1/user/operations/G/class-authorizations/c1",
            on("G"),
            "approval.class",
        ),
        (
            "propose_compartment_change",
            json!({"id": "c1", "change": "put_read_in", "subject": "person:a", "propagate": true}),
            "PUT",
            "/v1/user/compartments/c1/read-in/person%3Aa",
            at("compartment:c1"),
            "compartment.manage",
        ),
        (
            "propose_green_ink",
            json!({"operation_id": "G", "request_id": "r1", "change": "approve",
                   "body": {"note": "ok"}}),
            "POST",
            "/v1/user/operations/G/green-ink/r1/approve",
            on("G"),
            "approval.decide",
        ),
        (
            "propose_agent_link_revoke",
            json!({"link_id": "l1"}),
            "DELETE",
            "/v1/user/assistant/agent-links/l1",
            at("config:assistant"),
            ROUTE_DECIDES,
        ),
        (
            "propose_agent_link_accept",
            json!({"link_id": "l1"}),
            "POST",
            "/v1/user/assistant/agent-links/l1/confirm",
            at("config:assistant"),
            "assistant.own_agent",
        ),
        (
            "propose_key_revoke",
            json!({"id": "k1"}),
            "DELETE",
            "/v1/user/keys/k1",
            at("config:accounts"),
            ROUTE_DECIDES,
        ),
        (
            "propose_library_approval",
            json!({"station_id": "hq", "body": {"file": "a.so", "digest": "d", "trust": "pin"}}),
            "POST",
            "/v1/user/stations/hq/libraries/approve",
            at("config:plugin"),
            "plugin.manage",
        ),
        (
            "propose_mcp_tools",
            json!({"name": "files", "station_id": "hq"}),
            "POST",
            "/v1/user/mcp/files/tools",
            at("config:mcp"),
            "config.read",
        ),
        (
            "propose_mission_decision",
            json!({"operation_id": "G", "mission_id": "m1", "change": "overrule", "gate": "plan",
                   "decision": "approve", "reason": "r"}),
            "POST",
            "/v1/user/operations/G/missions/m1/reviews/plan/overrule",
            on("G"),
            "mission.review",
        ),
        (
            "propose_mission_decision",
            json!({"operation_id": "G", "mission_id": "m1", "change": "verify", "decision": "pass",
                   "reason": "r"}),
            "POST",
            "/v1/user/operations/G/missions/m1/verify",
            on("G"),
            "mission.verify",
        ),
        (
            "propose_pool_change",
            json!({"pool": "p", "account": "a", "change": "clear_limit"}),
            "POST",
            "/v1/user/assistant/pools/p/a/clear-limit",
            at("config:assistant"),
            "config.manage",
        ),
        (
            "propose_pool_change",
            json!({"operation_id": "G", "pool": "p", "account": "a",
                   "change": "remove_login_station", "station": "hq"}),
            "DELETE",
            "/v1/user/operations/G/pools/p/a/login/stations/hq",
            on("G"),
            "pool.manage",
        ),
        (
            "propose_report_change",
            json!({"change": "grant_clearance", "subject": "person:a", "classification": "secret"}),
            "PUT",
            "/v1/reports/clearances/person%3Aa",
            at("config:reports"),
            "access.manage",
        ),
        (
            "propose_resources_apply",
            json!({"records": [{"kind": "agents", "key": "009", "definition": {}}]}),
            "POST",
            "/v1/user/resources/apply",
            at("config:roster"),
            "roster.manage",
        ),
        (
            "propose_sleeper",
            json!({"operation_id": "G", "name": "nightly", "change": "fire", "supersede": true}),
            "POST",
            "/v1/user/operations/G/sleepers/nightly/fire",
            on("G"),
            "mission.control",
        ),
        (
            "propose_access_change",
            json!({"change": "set_chief", "revision": "r", "chief": ["person:a"]}),
            "PUT",
            "/v1/user/access/chief?revision=r",
            at("config:access"),
            "access.manage",
        ),
        (
            "propose_oo_preferences",
            json!({"body": {"appearance": {"theme": "dusk"}}}),
            "PUT",
            "/v1/user/oo-preferences",
            at("config:accounts"),
            ROUTE_DECIDES,
        ),
        (
            "propose_station_pairing",
            json!({"station_id": "hq"}),
            "DELETE",
            "/v1/user/stations/pairing/pin?station=hq",
            Scope::Resource("station:hq".to_owned()),
            "station.enroll",
        ),
        (
            "propose_mission_delete",
            json!({"operation_id": "G", "mission_ids": ["G-3"]}),
            "DELETE",
            "/v1/user/operations/G/missions/G-3",
            on("G"),
            "mission.delete",
        ),
        (
            "propose_mission_delete",
            json!({"operation_id": "G", "mission_ids": ["G-3", "G-4"]}),
            "POST",
            "/v1/user/operations/G/missions/delete",
            on("G"),
            "mission.delete",
        ),
        (
            "propose_run_delete",
            json!({"operation_id": "G", "run_id": "r-9"}),
            "DELETE",
            "/v1/user/runs/r-9",
            on("G"),
            "run.delete",
        ),
    ]
}

fn write_tool(name: &str) -> &'static super::super::actions::WriteTool {
    super::super::actions::write_tools()
        .iter()
        .find(|tool| tool.name == name)
        .unwrap()
}

#[test]
fn each_proposal_drafts_the_exact_request_and_names_what_the_person_needs() {
    for (tool, input, method, path, scope, action) in drafts() {
        let draft = write_tool(tool)
            .draft(&input, "p1", None)
            .unwrap_or_else(|refused| panic!("{tool}: {}", refused.text));
        assert_eq!(draft.call.method.as_str(), method, "{tool}");
        assert_eq!(draft.call.path, path, "{tool}");
        assert_eq!(draft.scope, scope, "{tool}");
        assert_eq!(draft.action, action, "{tool}");
    }
    let approve = write_tool("propose_green_ink")
        .draft(
            &json!({"operation_id": "G", "request_id": "r1", "change": "approve",
                    "body": {"note": "ok"}}),
            "p1",
            None,
        )
        .unwrap();
    assert_eq!(
        approve.call.body,
        ai6::wire::OpaqueJson::capture(json!({"note": "ok"})).ok()
    );
    assert!(approve.summary.contains("approve"), "{}", approve.summary);
}

#[test]
fn a_proposal_missing_what_its_route_needs_is_refused_before_anything_is_recorded() {
    let refused = [
        (
            "propose_agent_change",
            json!({"operation_id": "G", "change": "lower_clearance", "agent": "007",
                   "clearance": "desk"}),
        ),
        (
            "propose_agent_change",
            json!({"operation_id": "G", "change": "set_role", "role": "r"}),
        ),
        ("propose_mcp_tools", json!({"name": "files"})),
        (
            "propose_mission_decision",
            json!({"operation_id": "G", "mission_id": "m", "change": "settle"}),
        ),
        (
            "propose_green_ink",
            json!({"operation_id": "G", "request_id": "r", "change": "bless"}),
        ),
        (
            "propose_charge_change",
            json!({"scope": "bogus", "change": "restart"}),
        ),
        (
            "propose_pool_change",
            json!({"pool": "p", "account": "a", "change": "read_usage"}),
        ),
        (
            "propose_report_change",
            json!({"change": "reopen", "id": "r"}),
        ),
        (
            "propose_report_change",
            json!({"change": "mark", "id": "r"}),
        ),
        ("propose_resources_apply", json!({"records": []})),
        (
            "propose_green_ink",
            json!({"operation_id": "G", "request_id": "r", "change": "reject",
                   "body": {"reason": "a\u{202e}b"}}),
        ),
        (
            "propose_sleeper",
            json!({"operation_id": "G", "name": "n", "change": "delete"}),
        ),
        (
            "propose_access_change",
            json!({"operation_id": "G", "change": "set_chief", "revision": "r", "chief": []}),
        ),
    ];
    for (tool, input) in refused {
        let outcome = write_tool(tool).draft(&input, "p1", None);
        assert!(outcome.is_err(), "{tool} {input}");
    }
}

#[tokio::test]
async fn a_person_lacking_the_action_gets_no_proposal_from_any_new_tool() {
    let served = served(AssistantConfig::default()).await;
    let (mut app, job) = accepted(&served, &served.viewer, "Do it all.").await;
    for (tool, input, _, _, _, action) in drafts() {
        if action == ROUTE_DECIDES {
            continue;
        }
        let refused = call_tool(&served, &job.mcp_token, tool, input).await;
        assert_eq!(refused["isError"], true, "{tool}: {refused}");
        let text = refused["content"][0]["text"].as_str().unwrap();
        assert!(
            text.starts_with(&format!("Refused: the person may not {action}")),
            "{tool}: {text}"
        );
    }
    let frames = finish(&served, &mut app, &job).await;
    assert!(
        frames.iter().all(|frame| frame["type"] != "proposal"),
        "{frames:?}"
    );
    assert!(audits(&served, "moneypenny.confirmed").is_empty());
}

#[tokio::test]
async fn a_confirmed_key_revocation_goes_through_the_route_and_is_audited_as_theirs() {
    let served = served(AssistantConfig::default()).await;
    served
        .registry
        .put_api_key(&ai6::ApiKeyRecord::new(
            "key-1",
            "account-1",
            "operator-007",
            "Ann Operator",
            "old laptop",
            vec!["mission.read@operation:G".to_owned()],
            1.0,
        ))
        .unwrap();
    served
        .registry
        .put_api_key(&ai6::ApiKeyRecord::new(
            "key-2",
            "account-2",
            "viewer-007",
            "Vic Viewer",
            "theirs",
            vec!["mission.read@operation:G".to_owned()],
            1.0,
        ))
        .unwrap();
    let (mut app, job) = accepted(&served, &served.operator, "Revoke my old key.").await;
    // A key that is not there, and another person's, are no proposals.
    for refused in ["key-that-is-not-there", "key-2"] {
        let answer = call_tool(
            &served,
            &job.mcp_token,
            "propose_key_revoke",
            json!({"id": refused}),
        )
        .await;
        assert_eq!(answer["isError"], true, "{refused}: {answer}");
    }
    let proposed = call_tool(
        &served,
        &job.mcp_token,
        "propose_key_revoke",
        json!({"id": "key-1"}),
    )
    .await;
    assert_eq!(proposed["isError"], false, "{proposed}");
    let frames = finish(&served, &mut app, &job).await;
    let proposal = proposal_of(&frames);
    assert_eq!(proposal["status"], "pending");
    assert_eq!(proposal["request"]["method"], "DELETE");
    assert_eq!(proposal["request"]["path"], "/v1/user/keys/key-1");
    let summary = proposal["summary"].as_str().unwrap();
    assert!(
        summary.contains("\"old laptop\" of Ann Operator (operator-007)"),
        "{summary}"
    );
    // The card is told the route decides, not given an empty permission.
    assert_eq!(proposal["needs"]["route_decides"], true, "{proposal}");
    assert_eq!(proposal["needs"].get("action"), None, "{proposal}");
    assert!(audits(&served, "moneypenny.confirmed").is_empty());
    app.send(WsMessage::Text(
        json!({"type": "confirm", "proposal": proposal["id"]})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let frames = receive_until(&mut app, |frame| {
        frame["type"] == "proposal"
            && frame["proposal"]["status"] != "pending"
            && frame["proposal"]["status"] != "confirming"
    })
    .await;
    let settled = proposal_of(&frames);
    assert!(
        settled["result"]
            .as_str()
            .unwrap()
            .starts_with("AI6 answered"),
        "{settled}"
    );
    let confirmed = audits(&served, "moneypenny.confirmed");
    assert_eq!(confirmed.len(), 1);
    assert_eq!(confirmed[0].actor, "operator-007");
    // The audit names what was confirmed: the digest of the canonical body and of the reads.
    let target = &confirmed[0].target;
    assert!(
        target.starts_with(&format!(
            "{} {} propose_key_revoke body=sha256:",
            job.conversation_id,
            proposal["id"].as_str().unwrap()
        )),
        "{target}"
    );
    assert!(target.contains(" evidence=sha256:"), "{target}");
    assert!(target.contains(" /v1/user/keys/key-1"), "{target}");
    // She is told which proposal and how it went, never the text the person read.
    let told = take(&served, "hq").await;
    assert!(
        told.message
            .starts_with("[App: the person confirmed proposal-"),
        "{}",
        told.message
    );
    assert!(!told.message.contains("Ann Operator"), "{}", told.message);
}

#[test]
fn a_sign_in_credential_has_no_proposal_tool_and_its_routes_say_why() {
    let listed = listed_names();
    for gone in ["propose_account_pins", "propose_sign_in_policy"] {
        assert!(!listed.contains(gone), "{gone} is offered");
        assert!(
            super::super::actions::write_tools()
                .iter()
                .all(|tool| tool.name != gone),
            "{gone} is a write tool"
        );
    }
    for (method, path) in [
        ("POST", "/v1/user/accounts/{name}/pins"),
        ("PUT", "/v1/user/access/sign-in"),
        ("DELETE", "/v1/user/access/sign-in"),
    ] {
        let covered = ROUTES
            .iter()
            .find(|(m, p, _)| *m == method && *p == path)
            .unwrap_or_else(|| panic!("{method} {path} is not in the table"));
        assert!(
            matches!(covered.2, Cover::Exempt(_)),
            "{method} {path} has a proposal tool"
        );
    }
}

#[test]
fn enrollment_credentials_are_exempt_and_have_no_proposal_tool() {
    for (method, path) in [
        ("POST", "/v1/user/stations/pairing/invite"),
        ("POST", "/v1/user/stations/pairing/pin"),
        ("POST", "/v1/user/stations/pairing/submit"),
        ("POST", "/v1/user/stations/pairing/devices/inspect"),
        ("POST", "/v1/user/stations/pairing/devices/approve"),
        ("POST", "/v1/user/stations/pairing/devices/deny"),
    ] {
        let covered = ROUTES
            .iter()
            .find(|(m, p, _)| *m == method && *p == path)
            .unwrap_or_else(|| panic!("{method} {path} is not in the table"));
        assert!(
            matches!(covered.2, Cover::Exempt(reason) if reason.contains("credential")),
            "{method} {path} must be Cover::Exempt citing credential: {:?}",
            covered.2
        );
    }
}

fn saved(settings: Value) -> ai6::directorates::registry::oo_preferences::OoPreferences {
    ai6::directorates::registry::oo_preferences::OoPreferences::from_json(settings).unwrap()
}

#[tokio::test]
async fn an_oo_preferences_proposal_changes_nothing_until_the_person_confirms_it() {
    use ai6::directorates::registry::oo_preferences::OoPreferenceStore;
    let served = served(AssistantConfig::default()).await;
    served
        .registry
        .put_oo_preferences(
            "operator-007",
            &saved(json!({"appearance": {"theme": "light"}, "chat": {"width": 420}})),
        )
        .unwrap();
    let (mut app, job) = accepted(&served, &served.operator, "Make the app dusk.").await;
    // The assistant key and the other person's fields are no proposal.
    for refused in [
        json!({"body": {"assets": {"cdn": "all"}}}),
        json!({"body": {"appearance": {"theme": "no-such-theme"}}}),
        json!({"person_id": "viewer-007", "body": {}}),
    ] {
        let answer = call_tool(&served, &job.mcp_token, "propose_oo_preferences", refused).await;
        assert_eq!(answer["isError"], true, "{answer}");
    }
    let proposed = call_tool(
        &served,
        &job.mcp_token,
        "propose_oo_preferences",
        json!({"body": {"appearance": {"theme": "dusk"}, "chat": {"width": 420}}}),
    )
    .await;
    assert_eq!(proposed["isError"], false, "{proposed}");
    let frames = finish(&served, &mut app, &job).await;
    let proposal = proposal_of(&frames);
    assert_eq!(proposal["status"], "pending");
    assert_eq!(proposal["request"]["method"], "PUT");
    assert_eq!(proposal["request"]["path"], "/v1/user/oo-preferences");
    // The card shows the changed field before and after, and not the one that did not change.
    let summary = proposal["summary"].as_str().unwrap();
    assert!(
        summary.contains("appearance.theme: light -> dusk"),
        "{summary}"
    );
    assert!(!summary.contains("chat.width"), "{summary}");
    // Nothing was written, and nothing audited, before Confirm.
    assert_eq!(
        served.registry.oo_preferences("operator-007").unwrap(),
        Some(saved(
            json!({"appearance": {"theme": "light"}, "chat": {"width": 420}})
        ))
    );
    assert!(audits(&served, "oo_preferences.write_requested").is_empty());
    assert!(audits(&served, "moneypenny.confirmed").is_empty());

    app.send(WsMessage::Text(
        json!({"type": "confirm", "proposal": proposal["id"]})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    receive_until(&mut app, |frame| {
        frame["type"] == "proposal"
            && frame["proposal"]["status"] != "pending"
            && frame["proposal"]["status"] != "confirming"
    })
    .await;
    assert_eq!(
        served.registry.oo_preferences("operator-007").unwrap(),
        Some(saved(
            json!({"appearance": {"theme": "dusk"}, "chat": {"width": 420}})
        ))
    );
    let written = audits(&served, "oo_preferences.write_requested");
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].actor, "operator-007");
    assert_eq!(written[0].target, "operator-007");
    let confirmed = audits(&served, "moneypenny.confirmed");
    assert_eq!(confirmed.len(), 1);
    assert_eq!(confirmed[0].actor, "operator-007");
    assert!(
        confirmed[0]
            .target
            .contains(" propose_oo_preferences body=sha256:"),
        "{}",
        confirmed[0].target
    );
    // Nobody else's preferences were touched.
    assert!(
        served
            .registry
            .oo_preferences("viewer-007")
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn the_oo_preferences_tool_reads_only_the_signed_in_persons_own() {
    use ai6::directorates::registry::oo_preferences::OoPreferenceStore;
    let served = served(AssistantConfig::default()).await;
    served
        .registry
        .put_oo_preferences(
            "operator-007",
            &saved(json!({"appearance": {"theme": "dusk"}})),
        )
        .unwrap();
    served
        .registry
        .put_oo_preferences(
            "viewer-007",
            &saved(json!({"appearance": {"theme": "light"}})),
        )
        .unwrap();
    for (token, mine, theirs) in [
        (&served.operator, "dusk", "light"),
        (&served.viewer, "light", "dusk"),
    ] {
        let (_app, job) = accepted(&served, token, "What are my settings?").await;
        let read = call_tool(&served, &job.mcp_token, "oo_preferences", json!({})).await;
        assert_eq!(read["isError"], false, "{read}");
        let text = read["content"][0]["text"].as_str().unwrap();
        assert!(text.contains(mine), "{text}");
        assert!(!text.contains(theirs), "{text}");
        // The tool takes no person: naming one is refused, never read.
        let other = call_tool(
            &served,
            &job.mcp_token,
            "oo_preferences",
            json!({"person_id": "operator-007"}),
        )
        .await;
        assert_eq!(other["isError"], true, "{other}");
    }
}

#[tokio::test]
async fn a_delete_proposal_removes_nothing_until_the_person_confirms_it() {
    use ai6::directorates::registry::backend::*;
    let served = served(AssistantConfig::default()).await;
    let brief: ai6::Brief = serde_json::from_value(
        json!({"title": "old", "id": "old", "operation": "G", "source": "manual"}),
    )
    .unwrap();
    let entered = served
        .registry
        .enter_brief(&brief, &ai6::MissionEntry::person(Some("G")))
        .unwrap();
    let (uid, handle) = (entered.key(), entered.handle.clone().unwrap());
    served
        .registry
        .claim_with_lease(
            Some(&uid),
            "worker",
            Duration::from_secs(60),
            ai6::LeaseMeta::default(),
        )
        .unwrap()
        .unwrap();
    let claimed = served.registry.read_claimed(&uid).unwrap().unwrap();
    served
        .registry
        .finish(
            &claimed,
            &ai6::MissionOutcome::bare(false),
            false,
            None,
            Some("worker"),
        )
        .unwrap();

    // Someone who may not delete is given no proposal.
    let (_app, other) = accepted(&served, &served.operator, "Delete the old Mission.").await;
    let refused = call_tool(
        &served,
        &other.mcp_token,
        "propose_mission_delete",
        json!({"operation_id": "G", "mission_ids": [handle]}),
    )
    .await;
    assert_eq!(refused["isError"], true, "{refused}");

    let (mut app, job) = accepted(&served, &served.admin, "Delete the old Mission.").await;
    for malformed in [
        json!({"operation_id": "G", "mission_ids": []}),
        json!({"operation_id": "G"}),
    ] {
        let answer = call_tool(&served, &job.mcp_token, "propose_mission_delete", malformed).await;
        assert_eq!(answer["isError"], true, "{answer}");
    }
    let proposed = call_tool(
        &served,
        &job.mcp_token,
        "propose_mission_delete",
        json!({"operation_id": "G", "mission_ids": [handle]}),
    )
    .await;
    assert_eq!(proposed["isError"], false, "{proposed}");
    let frames = finish(&served, &mut app, &job).await;
    let proposal = proposal_of(&frames);
    assert_eq!(proposal["status"], "pending");
    assert_eq!(proposal["request"]["method"], "DELETE");
    assert_eq!(
        proposal["request"]["path"],
        format!("/v1/user/operations/G/missions/{handle}")
    );
    assert_eq!(proposal["needs"]["action"], "mission.delete");
    let summary = proposal["summary"].as_str().unwrap();
    assert!(summary.contains(&handle), "{summary}");
    // Nothing was deleted, and nothing audited, before Confirm.
    assert!(served.registry.filed_brief(&uid).unwrap().is_some());
    assert!(audits(&served, "mission.delete").is_empty());

    app.send(WsMessage::Text(
        json!({"type": "confirm", "proposal": proposal["id"]})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    receive_until(&mut app, |frame| {
        frame["type"] == "proposal"
            && frame["proposal"]["status"] != "pending"
            && frame["proposal"]["status"] != "confirming"
    })
    .await;
    assert!(served.registry.filed_brief(&uid).unwrap().is_none());
    let written = audits(&served, "mission.delete");
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].actor, "admin-007");
    assert_eq!(
        written[0].resource.as_deref(),
        Some(format!("mission:{uid}").as_str())
    );
}
