//! The read tools for the routes of the gateway the first tools did not cover: each asks one
//! route as the person, so the route's own authorization decides, and says what it needs.
//! [`super::read_tools`] merges them with the first set, sorted by name.

use axum::http::Method;
use guatiao::{FromValue, Schema};
use serde::Serialize;

use super::mcp::{self, NoArguments, ToolInteger};
use super::{
    Arguments, Call, MissionArgs, OperationArgs, Plan, ReadTool, checked_id, checked_optional_id,
    encode, prepare,
};

fn read(path: String) -> Result<Plan, String> {
    Ok(Plan::Read(vec![("result", Call::get(path))]))
}

/// `path` with the query pairs that are given.
fn with_query(path: String, pairs: &[(&str, Option<String>)]) -> String {
    let query: Vec<String> = pairs
        .iter()
        .filter_map(|(name, value)| {
            value
                .as_ref()
                .map(|value| format!("{name}={}", encode(value)))
        })
        .collect();
    if query.is_empty() {
        path
    } else {
        format!("{path}?{}", query.join("&"))
    }
}

/// A required identifier the input left out is refused by name.
fn need<'a>(value: &'a Option<String>, name: &str) -> Result<&'a str, String> {
    checked_id(
        value
            .as_deref()
            .ok_or_else(|| format!("{name} is required"))?,
        name,
    )
}

/// `/v1/user/operations/{operation_id}/missions/{mission_id}/{tail}`.
fn mission_path(operation_id: &str, mission_id: &str, tail: &str) -> Result<String, String> {
    Ok(format!(
        "/v1/user/operations/{}/missions/{}/{tail}",
        encode(checked_id(operation_id, "operation_id")?),
        encode(checked_id(mission_id, "mission_id")?)
    ))
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct AccountPinsArgs {
    /// The account name.
    name: String,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct AgentsArgs {
    /// The Operation, as the board or profile names it.
    operation_id: String,
    /// The scorecard instead of the list.
    scorecard: Option<bool>,
    /// Days the scorecard covers; 0 is every run on record.
    window_days: Option<ToolInteger>,
}

#[derive(Clone, Copy, FromValue, Schema)]
#[map(rename_all = "snake_case")]
enum DocumentOf {
    Brief,
    Charge,
    GreenInk,
    HeldBrief,
    Report,
    Reviews,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct DocumentArgs {
    /// Which document.
    of: DocumentOf,
    /// The Operation, as the board or profile names it.
    operation_id: Option<String>,
    /// The Mission: its UID or any handle it had.
    mission_id: Option<String>,
    /// A held brief's key.
    key: Option<String>,
    /// A green ink request's ID.
    request_id: Option<String>,
    /// A charge: m, operation:CODENAME or station:ID.
    scope: Option<String>,
    /// A Report's ID.
    id: Option<String>,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct IssueProposalArgs {
    /// The Operation, as the board or profile names it.
    operation_id: String,
    /// As issue_proposals lists it.
    id: String,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct LibrariesArgs {
    /// The Station.
    station_id: String,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct MissionControlStatusArgs {
    /// The Operation, as the board or profile names it.
    operation_id: String,
    /// The Mission: its UID or any handle it had.
    mission_id: String,
    /// The control.
    control_id: String,
}

#[derive(Clone, Copy, FromValue, Schema)]
#[map(rename_all = "snake_case")]
enum LedgerView {
    Current,
    Full,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct MissionLedgerArgs {
    /// The Operation, as the board or profile names it.
    operation_id: String,
    /// The Mission: its UID or any handle it had.
    mission_id: String,
    /// Current context, or every line.
    view: Option<LedgerView>,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct MissionIdArgs {
    /// The Mission: its UID or any handle it had.
    mission_id: String,
}

#[derive(Clone, Copy, FromValue, Schema)]
#[map(rename_all = "snake_case")]
enum SearchState {
    New,
    Held,
    Claimed,
    Done,
    Failed,
}

impl SearchState {
    fn name(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Held => "held",
            Self::Claimed => "claimed",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct MissionSearchArgs {
    /// The Operation, as the board or profile names it.
    operation_id: Option<String>,
    /// Only Missions assigned this Agent.
    agent: Option<String>,
    /// Only Missions in this state.
    state: Option<SearchState>,
    /// A piece of a handle.
    handle: Option<String>,
    /// A tracker item's key, number or code.
    ticket: Option<String>,
    /// Words that must each appear in the brief or the outcome.
    text: Option<String>,
    /// How many Missions at most.
    limit: Option<ToolInteger>,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct PrincipalsArgs {
    /// Words to look for.
    q: Option<String>,
    /// How many at most.
    limit: Option<ToolInteger>,
    /// IDs to name, instead of a search.
    ids: Option<Vec<String>>,
}

/// The body of the lookup by ID.
#[derive(Serialize)]
struct PrincipalIds<'a> {
    ids: &'a [String],
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct ProvidersArgs {
    /// Only this Station.
    station_id: Option<String>,
    /// Only providers of this Guatiao kind.
    kind: Option<String>,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct RecordFormArgs {
    /// The record kind.
    kind: String,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct ReportSourceArgs {
    /// The source key.
    key: String,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct ReportVersionsArgs {
    /// The Report's ID.
    id: String,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct RunArgs {
    /// The Run's UID or provider ID.
    run_id: String,
}

#[derive(FromValue, Schema)]
#[map(deny_unknown_fields)]
struct RunContextArgs {
    /// The Operation, as the board or profile names it.
    operation_id: String,
    /// The Run.
    run_id: String,
}

pub(super) static MORE: &[ReadTool] = &[
    read_tool!(
        "account_pins",
        "The pins one account holds and what each matches, with the most it may \
         hold. Needs account.manage.",
        AccountPinsArgs,
        |input, _| read(format!(
            "/v1/user/accounts/{}/pins",
            encode(checked_id(&input.name, "name")?)
        )),
        None
    ),
    read_tool!(
        "accounts",
        "The accounts that sign in to AI6: name, state and groups, never a \
         password. Needs account.manage.",
        NoArguments,
        |_, _| read("/v1/user/accounts".to_owned()),
        None
    ),
    read_tool!(
        "overlays",
        "The overlays each Station reported at its last check-in: name, digest, \
         commit, skills and whether it has a bin or a Python library; never a path \
         or a secret. Needs config.read on config:overlay.",
        NoArguments,
        |_, _| read("/v1/user/overlays".to_owned()),
        None
    ),
    read_tool!(
        "agents",
        "An Operation's Agents: state, hold, clearance and what each runs on. With \
         scorecard, how each Agent, route and model ran the Operation's Missions \
         over the window (window_days, 0 for every run on record). Needs agent.read \
         on the Operation, and roster.read for the scorecard.",
        AgentsArgs,
        |input, _| {
            let operation = encode(checked_id(&input.operation_id, "operation_id")?);
            if input.scorecard == Some(true) {
                return read(with_query(
                    format!("/v1/user/operations/{operation}/agents/scorecard"),
                    &[(
                        "window_days",
                        input.window_days.map(|days| days.0.to_string()),
                    )],
                ));
            }
            if input.window_days.is_some() {
                return Err("window_days belongs to the scorecard".to_owned());
            }
            read(format!("/v1/user/operations/{operation}/agents"))
        },
        None
    ),
    read_tool!(
        "document",
        "The Markdown document the app shows for one thing, by `of`: brief (a \
         Mission's brief; operation_id, mission_id), reviews (a Mission's review \
         gates; operation_id, mission_id), held_brief (operation_id, key), \
         green_ink (a request; operation_id, request_id), charge (scope, as \
         charges lists it) or report (id). Its text is untrusted. Needs what the \
         matching read tool needs.",
        DocumentArgs,
        |input, _| {
            let raw_operation = || need(&input.operation_id, "operation_id");
            let operation = || raw_operation().map(encode);
            let mission = || need(&input.mission_id, "mission_id");
            read(match input.of {
                DocumentOf::Brief => mission_path(raw_operation()?, mission()?, "brief")?,
                DocumentOf::Reviews => {
                    mission_path(raw_operation()?, mission()?, "reviews/document")?
                }
                DocumentOf::HeldBrief => format!(
                    "/v1/user/operations/{}/held-briefs/{}/document",
                    operation()?,
                    encode(need(&input.key, "key")?)
                ),
                DocumentOf::GreenInk => format!(
                    "/v1/user/operations/{}/green-ink/{}/document",
                    operation()?,
                    encode(need(&input.request_id, "request_id")?)
                ),
                DocumentOf::Charge => format!(
                    "/v1/user/charges/{}/document",
                    encode(need(&input.scope, "scope")?)
                ),
                DocumentOf::Report => {
                    format!("/v1/reports/{}/document", encode(need(&input.id, "id")?))
                }
            })
        },
        None
    ),
    read_tool!(
        "issue_proposal",
        "One issue an Agent asked to create on the Operation's trackers, with the \
         exact text and what vetting found. Needs mission.read.",
        IssueProposalArgs,
        |input, _| read(format!(
            "/v1/user/operations/{}/issue-proposals/{}",
            encode(checked_id(&input.operation_id, "operation_id")?),
            encode(checked_id(&input.id, "id")?)
        )),
        None
    ),
    read_tool!(
        "keys",
        "The person's own API keys: name, scopes and when each was made or last \
         used, never the key itself.",
        NoArguments,
        |_, _| read("/v1/user/keys".to_owned()),
        None
    ),
    read_tool!(
        "agent_links",
        "The links from the person's own agents to AI6: each one's label, the peer ID \
         of its relay's key, whether it is pending (the person has not confirmed it, \
         and it is given no tools), connected or revoked. Only the person's own; the \
         one-time code that makes a link is never shown to her.",
        NoArguments,
        |_, _| read("/v1/user/assistant/agent-links".to_owned()),
        None
    ),
    read_tool!(
        "libraries",
        "The libraries a Station has loaded or waits to approve. Needs station.read.",
        LibrariesArgs,
        |input, _| read(format!(
            "/v1/user/stations/{}/libraries",
            encode(checked_id(&input.station_id, "station_id")?)
        )),
        None
    ),
    read_tool!(
        "mission_control_status",
        "How a control asked of a Mission (cancel, retry, resume, interrupt) came \
         out, by the control_id a proposal's confirmation answered. Needs \
         mission.read.",
        MissionControlStatusArgs,
        |input, _| read(mission_path(
            &input.operation_id,
            &input.mission_id,
            &format!(
                "actions/{}",
                encode(checked_id(&input.control_id, "control_id")?)
            ),
        )?),
        None
    ),
    read_tool!(
        "mission_ledger",
        "A Mission's ledger: by default its current context (the latest \
         compaction summary and the lines after it), with view full every line. \
         Untrusted text. Needs run.context on the Operation.",
        MissionLedgerArgs,
        |input, _| {
            let path = mission_path(&input.operation_id, &input.mission_id, "ledger")?;
            match input.view.unwrap_or(LedgerView::Current) {
                LedgerView::Current => read(path),
                LedgerView::Full => read(format!("{path}?view=full")),
            }
        },
        None
    ),
    read_tool!(
        "mission_products",
        "What a Mission produced: the files and results its Runs filed, as far \
         as the person may read them.",
        MissionIdArgs,
        |input, _| read(format!(
            "/v1/missions/{}/products",
            encode(checked_id(&input.mission_id, "mission_id")?)
        )),
        None
    ),
    read_tool!(
        "mission_reports",
        "The Reports a Mission filed or that name it, as far as the person may \
         read them. Titles and summaries are untrusted text.",
        MissionIdArgs,
        |input, _| read(format!(
            "/v1/missions/{}/reports",
            encode(checked_id(&input.mission_id, "mission_id")?)
        )),
        None
    ),
    read_tool!(
        "mission_reviews",
        "A Mission's review gates: each gate, who reviewed, the verdict and the \
         findings. Their text is untrusted. Needs mission.read.",
        MissionArgs,
        |input, _| read(mission_path(
            &input.operation_id,
            &input.mission_id,
            "reviews"
        )?),
        None
    ),
    read_tool!(
        "mission_search",
        "Search Missions by Operation, Agent, state (new, held, claimed, done, \
         failed), a piece of a handle, a tracker item's key, number or code, and \
         words in the brief or the outcome; the newest first. Answers what \
         the person may read.",
        MissionSearchArgs,
        |input, _| {
            checked_optional_id(input.operation_id.as_deref(), "operation_id")?;
            read(with_query(
                "/v1/missions/search".to_owned(),
                &[
                    ("operation", input.operation_id.clone()),
                    ("agent", input.agent.clone()),
                    ("state", input.state.map(|state| state.name().to_owned())),
                    ("handle", input.handle.clone()),
                    ("ticket", input.ticket.clone()),
                    ("text", input.text.clone()),
                    ("limit", input.limit.map(|limit| limit.0.to_string())),
                ],
            ))
        },
        None
    ),
    read_tool!(
        "models",
        "What models, efforts and modes each Station found for its pools, \
         accounts, Agents and routes. Needs roster.read.",
        NoArguments,
        |_, _| read("/v1/user/models".to_owned()),
        None
    ),
    read_tool!(
        "principals",
        "People and groups AI6 has seen. With q, those whose name, account name \
         or ID holds every word (needs access.read); with ids, the ones among \
         them AI6 knows, yourself always. Use it to turn an ID into a name.",
        PrincipalsArgs,
        |input, _| {
            if let Some(ids) = &input.ids {
                if input.q.is_some() || input.limit.is_some() {
                    return Err("ids and q are two different asks".to_owned());
                }
                return Ok(Plan::Read(vec![(
                    "result",
                    Call {
                        method: Method::POST,
                        path: "/v1/user/principals".to_owned(),
                        body: Some(
                            serde_json::to_value(PrincipalIds { ids })
                                .expect("IDs are written as JSON"),
                        ),
                    },
                )]));
            }
            read(with_query(
                "/v1/user/principals".to_owned(),
                &[
                    ("q", input.q.clone()),
                    ("limit", input.limit.map(|limit| limit.0.to_string())),
                ],
            ))
        },
        None
    ),
    read_tool!(
        "providers",
        "The Guatiao providers loaded, by Station, optionally of one kind or one \
         Station. Needs station.read.",
        ProvidersArgs,
        |input, _| {
            let path = match checked_optional_id(input.station_id.as_deref(), "station_id")? {
                Some(station) => format!("/v1/user/stations/{}/providers", encode(station)),
                None => "/v1/user/providers".to_owned(),
            };
            read(with_query(path, &[("kind", input.kind.clone())]))
        },
        None
    ),
    read_tool!(
        "record_form",
        "The form of a configuration record kind: its fields, their types, \
         defaults and limits, to draft a propose_* definition from. kind is \
         compartment, or a roster kind (operations, agents, roles, covers, \
         assistant, ...).",
        RecordFormArgs,
        |input, _| {
            let kind = checked_id(&input.kind, "kind")?;
            read(if kind == "compartment" {
                "/v1/user/compartment-form".to_owned()
            } else {
                format!("/v1/user/roster/{}/schema", encode(kind))
            })
        },
        None
    ),
    read_tool!(
        "report_clearances",
        "The clearances granted for Reports, and the classifications. Needs the \
         Reports clearance-read action.",
        NoArguments,
        |_, _| read("/v1/reports/clearances".to_owned()),
        None
    ),
    read_tool!(
        "report_source",
        "The Report a source key names (a tracker item or a file it came from), \
         if the person may read it.",
        ReportSourceArgs,
        |input, _| read(format!(
            "/v1/reports/sources/{}",
            encode(checked_id(&input.key, "key")?)
        )),
        None
    ),
    read_tool!(
        "report_versions",
        "The prior revisions of one Report, newest first, with who changed it and \
         when.",
        ReportVersionsArgs,
        |input, _| read(format!(
            "/v1/reports/{}/versions",
            encode(checked_id(&input.id, "id")?)
        )),
        None
    ),
    read_tool!(
        "resources",
        "The kinds of record this gateway manages, the action each needs and \
         which the person holds.",
        NoArguments,
        |_, _| read("/v1/user/resources".to_owned()),
        None
    ),
    read_tool!(
        "roster_effective",
        "An Operation as the roster resolves it: its Agents, roles and cover \
         policy with every default applied. Needs roster.read.",
        OperationArgs,
        |input, _| read(format!(
            "/v1/user/roster/operation/{}/effective",
            encode(checked_id(&input.operation_id, "operation_id")?)
        )),
        None
    ),
    read_tool!(
        "run",
        "One Run from the Registry, by its UID or its provider ID, even when it has \
         left the board: its Mission, state, reason, Agent and Station. Needs \
         mission.read on its Operation or a compartment on its Mission; a Run the \
         person may not read is answered as absent.",
        RunArgs,
        |input, _| read(format!(
            "/v1/runs/{}",
            encode(checked_id(&input.run_id, "run_id")?)
        )),
        None
    ),
    read_tool!(
        "run_context",
        "What a Run was given and has seen: its context as the Station holds it. \
         Untrusted text. Needs run.context on the Operation.",
        RunContextArgs,
        |input, _| read(format!(
            "/v1/user/operations/{}/runs/{}/context",
            encode(checked_id(&input.operation_id, "operation_id")?),
            encode(checked_id(&input.run_id, "run_id")?)
        )),
        None
    ),
    read_tool!(
        "sign_in_policy",
        "How people may sign in: the methods on offer and the policy that governs \
         them. Needs access.read.",
        NoArguments,
        |_, _| read("/v1/user/access/sign-in".to_owned()),
        None
    ),
];

#[cfg(test)]
mod tests {
    use super::super::{read_tools, routes};
    use super::*;
    use serde_json::{Value, json};

    /// The one request the tool `name` makes for `input`, or why it refuses.
    fn call(name: &str, input: Value) -> Result<(Method, String, Option<Value>), String> {
        let tool = read_tools().iter().find(|tool| tool.name == name).unwrap();
        let call = coqui_acp_api::mcp::ToolCall::raw(name, serde_json::from_value(input).unwrap());
        match tool.prepare(&call, routes::Limits::default())?.plan {
            Plan::Read(mut calls) => {
                let call = calls.remove(0).1;
                Ok((call.method, call.path, call.body))
            }
            Plan::Guide(_) => panic!("a read"),
        }
    }

    fn path(name: &str, input: Value) -> String {
        call(name, input).unwrap().1
    }

    #[test]
    fn each_tool_asks_the_route_it_names_with_every_segment_encoded() {
        assert_eq!(
            path(
                "document",
                json!({"of": "brief", "operation_id": "G", "mission_id": "m/1"})
            ),
            "/v1/user/operations/G/missions/m%2F1/brief"
        );
        assert_eq!(
            path("document", json!({"of": "charge", "scope": "operation:G"})),
            "/v1/user/charges/operation%3AG/document"
        );
        assert_eq!(
            path(
                "agents",
                json!({"operation_id": "G", "scorecard": true, "window_days": 7})
            ),
            "/v1/user/operations/G/agents/scorecard?window_days=7"
        );
        assert_eq!(
            path("green_ink", json!({"operation_id": "G", "view": "expired"})),
            "/v1/user/operations/G/green-ink/expired"
        );
        assert_eq!(
            path("compartments", json!({"id": "c 1"})),
            "/v1/user/compartments/c%201"
        );
        assert_eq!(path("pools", json!({})), "/v1/user/assistant/pools");
        assert_eq!(
            path(
                "mission_ledger",
                json!({"operation_id": "G", "mission_id": "m", "view": "full"})
            ),
            "/v1/user/operations/G/missions/m/ledger?view=full"
        );
        assert_eq!(
            path(
                "mission_search",
                json!({"operation_id": "G", "text": "a b", "limit": 5})
            ),
            "/v1/missions/search?operation=G&text=a%20b&limit=5"
        );
        assert_eq!(path("run", json!({"run_id": "r 1"})), "/v1/runs/r%201");
        assert_eq!(
            path("record_form", json!({"kind": "compartment"})),
            "/v1/user/compartment-form"
        );
        assert_eq!(
            path("providers", json!({"station_id": "hq", "kind": "agent"})),
            "/v1/user/stations/hq/providers?kind=agent"
        );
    }

    #[test]
    fn a_lookup_by_id_is_the_one_read_that_posts_and_never_mixes_with_a_search() {
        let (method, path, body) = call("principals", json!({"ids": ["a", "b"]})).unwrap();
        assert_eq!(
            (method, path.as_str()),
            (Method::POST, "/v1/user/principals")
        );
        assert_eq!(body, Some(json!({"ids": ["a", "b"]})));
        assert!(call("principals", json!({"ids": [], "q": "x"})).is_err());
    }

    #[test]
    fn no_description_holds_the_indentation_of_a_line_continuation_that_was_lost() {
        let lost = " ".repeat(8);
        for tool in read_tools() {
            assert!(!tool.description.contains(&lost), "{}", tool.name);
        }
        for tool in crate::moneypenny::actions::write_tools() {
            assert!(!tool.description.contains(&lost), "{}", tool.name);
        }
    }
    #[test]
    fn input_that_does_not_fit_the_tool_is_refused_before_a_request() {
        assert!(call("document", json!({"of": "brief", "operation_id": "G"})).is_err());
        assert!(call("document", json!({"of": "nothing"})).is_err());
        assert!(call("agents", json!({"operation_id": "G", "window_days": 3})).is_err());
        assert!(call("green_ink", json!({"operation_id": "G", "view": "all"})).is_err());
        assert!(call("mission_search", json!({"state": "lost"})).is_err());
    }
}
