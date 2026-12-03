//! The write tools for the routes of the gateway the first proposals did not cover. Each one
//! only drafts the exact request, as [`super::WriteTool`] does: nothing runs before the person
//! confirms it, and then through the route itself, so the route's own checks and audit apply.
//!
//! A tool that takes a `body` passes the JSON the route takes; the route reads it strictly
//! when it is confirmed, and says why when it refuses. [`super::write_tools`] merges these with
//! the first set, sorted by name.

use axum::http::Method;
use serde_json::{Map, Value, json};

use super::{Call, Draft, ROSTER_KINDS, ROUTE_DECIDES, Scope, WriteTool, assistant_record, post};
use crate::moneypenny::tools::{encode, id, object, operation, optional_id, string, text};

fn put(path: String, body: Option<Value>) -> Call {
    Call {
        method: Method::PUT,
        path,
        body,
    }
}

fn delete(path: String) -> Call {
    Call {
        method: Method::DELETE,
        path,
        body: None,
    }
}

fn change_of(input: &Map<String, Value>) -> Result<&str, String> {
    string(input, "change").ok_or_else(|| "change is required".to_owned())
}

fn choices(words: &[&str], description: &str) -> Value {
    json!({"type": "string", "enum": words, "description": description})
}

fn body_schema(description: &str) -> Value {
    json!({"type": "object", "description": description})
}

/// The `body` input, which must be an object.
fn body_of(input: &Map<String, Value>) -> Result<Value, String> {
    match input.get("body") {
        Some(body) if body.is_object() => Ok(body.clone()),
        _ => Err("body is required, an object".to_owned()),
    }
}

/// A required, non-blank `reason`.
fn reason_of(input: &Map<String, Value>) -> Result<&str, String> {
    string(input, "reason")
        .filter(|reason| !reason.trim().is_empty())
        .ok_or_else(|| "reason is required".to_owned())
}

fn on_operation(operation: &str, action: &'static str, call: Call, summary: String) -> Draft {
    Draft {
        summary,
        call,
        scope: Scope::Operation(operation.to_owned()),
        action,
    }
}

/// Where the person needs the control of a charge or of a Report's scope: `m`, `operation:ID`
/// or `station:ID`.
pub(super) fn control_of(scope: &str) -> Result<(Scope, &'static str), String> {
    match scope.parse::<ai6::ChargeScope>() {
        Ok(ai6::ChargeScope::Operation(operation)) => {
            Ok((Scope::Operation(operation), "mission.control"))
        }
        Ok(ai6::ChargeScope::Station(station)) => Ok((
            Scope::Resource(format!("station:{station}")),
            "station.configure",
        )),
        Ok(ai6::ChargeScope::M) => Ok((
            Scope::Resource("config:charge".to_owned()),
            "station.configure",
        )),
        _ => Err(format!("{scope:?} is not operation:ID, station:ID or m")),
    }
}

pub(super) static MORE: &[WriteTool] = &[
    WriteTool {
        typed: false,
        name: "propose_agent_change",
        description: "Propose a change of an Operation's Agents: set or remove an Agent role \
                      (set_role, body is the role with its id), lift a hold on an Agent or one \
                      of its routes (lift_hold), hold an Agent at a clearance (lower_clearance: \
                      desk, field or 00, with a reason, optionally expires_in_secs) or give it \
                      back its own (restore_clearance), or quarantine an Agent with a reason or \
                      release it. Nothing changes until the person confirms it in the app. \
                      Needs agent.configure.",
        schema: || {
            object(
                &[
                    operation(),
                    (
                        "change",
                        choices(
                            &[
                                "set_role",
                                "remove_role",
                                "lift_hold",
                                "lower_clearance",
                                "restore_clearance",
                                "quarantine",
                                "release_quarantine",
                                "release_quarantine_everywhere",
                            ],
                            "What to do.",
                        ),
                    ),
                    ("role", text("The role's id, for set_role and remove_role.")),
                    (
                        "agent",
                        text("The Agent's codename, for every change but the roles."),
                    ),
                    ("body", body_schema("The role, for set_role.")),
                    (
                        "reason",
                        text("Why, for lower_clearance, quarantine and its release."),
                    ),
                    (
                        "clearance",
                        choices(&["desk", "field", "00"], "For lower_clearance."),
                    ),
                    (
                        "expires_in_secs",
                        json!({"type": "integer", "description": "How long lower_clearance lasts."}),
                    ),
                    (
                        "handler",
                        text("For lift_hold: only the hold on this route's handler."),
                    ),
                    ("model", text("For lift_hold, with handler.")),
                    ("pool", text("For lift_hold, with handler.")),
                ],
                &["change"],
            )
        },
        plan: |input, _| {
            // The record of every Operation is lifted by the one who holds `agent.configure` on
            // the Agents' own resource, not on an Operation.
            if change_of(input)? == "release_quarantine_everywhere" {
                let agent = id(input, "agent")?;
                return Ok(Draft {
                    summary: format!(
                        "Release Agent {agent} from quarantine in every Operation: {}",
                        reason_of(input)?
                    ),
                    call: post(
                        format!("/v1/user/quarantine/{}/release", encode(agent)),
                        Some(json!({"reason": reason_of(input)?})),
                    ),
                    scope: Scope::Resource("config:agent".to_owned()),
                    action: "agent.configure",
                });
            }
            let operation = id(input, "operation_id")?;
            let base = format!("/v1/user/operations/{}", encode(operation));
            let change = change_of(input)?;
            let agent_path = |tail: &str| -> Result<String, String> {
                Ok(format!(
                    "{base}/agents/{}/{tail}",
                    encode(id(input, "agent")?)
                ))
            };
            let (call, summary) = match change {
                "set_role" => {
                    let role = id(input, "role")?;
                    (
                        put(
                            format!("{base}/agent-roles/{}", encode(role)),
                            Some(body_of(input)?),
                        ),
                        format!("Set Agent role {role}"),
                    )
                }
                "remove_role" => {
                    let role = id(input, "role")?;
                    (
                        delete(format!("{base}/agent-roles/{}", encode(role))),
                        format!("Remove Agent role {role}"),
                    )
                }
                "lift_hold" => {
                    let mut query = Vec::new();
                    for name in ["handler", "model", "pool"] {
                        if let Some(value) = optional_id(input, name)? {
                            query.push(format!("{name}={}", encode(value)));
                        }
                    }
                    let mut path = agent_path("hold")?;
                    if !query.is_empty() {
                        path.push_str(&format!("?{}", query.join("&")));
                    }
                    (
                        delete(path),
                        format!("Lift the hold on Agent {}", id(input, "agent")?),
                    )
                }
                "lower_clearance" => {
                    let mut body = json!({
                        "clearance": string(input, "clearance").ok_or("clearance is required")?,
                        "reason": reason_of(input)?,
                    });
                    if let Some(seconds) = input.get("expires_in_secs") {
                        body["expires_in_secs"] = seconds.clone();
                    }
                    (
                        put(agent_path("clearance")?, Some(body.clone())),
                        format!(
                            "Hold Agent {} at clearance {}",
                            id(input, "agent")?,
                            body["clearance"]
                        ),
                    )
                }
                "restore_clearance" => (
                    delete(agent_path("clearance")?),
                    format!("Give Agent {} its own clearance back", id(input, "agent")?),
                ),
                "quarantine" => (
                    post(
                        format!("{base}/quarantine/{}", encode(id(input, "agent")?)),
                        Some(json!({"reason": reason_of(input)?})),
                    ),
                    format!("Quarantine Agent {}", id(input, "agent")?),
                ),
                "release_quarantine" => (
                    post(
                        format!("{base}/quarantine/{}/release", encode(id(input, "agent")?)),
                        Some(json!({"reason": reason_of(input)?})),
                    ),
                    format!(
                        "Release Agent {} from quarantine: {}",
                        id(input, "agent")?,
                        reason_of(input)?
                    ),
                ),
                _ => return Err("unknown change".to_owned()),
            };
            Ok(on_operation(
                operation,
                "agent.configure",
                call,
                format!("{summary} in Operation {operation}"),
            ))
        },
    },
    WriteTool {
        typed: false,
        name: "propose_charge_change",
        description: "Propose acknowledging that the person saw a charge fail its last turns \
                      (ends its attention item), or restarting a charge: its standing Run ends \
                      and its next turn starts in a fresh one given the logbook, after any turn \
                      under way. Nothing changes until the person confirms it in the app. Needs \
                      the control of the charge's scope (mission.control on an Operation, \
                      station.configure on a Station or M) and charge.converse.",
        schema: || {
            object(
                &[
                    (
                        "scope",
                        text("The charge: `m`, `operation:CODENAME` or `station:ID`."),
                    ),
                    (
                        "change",
                        choices(&["acknowledge", "restart"], "What to do."),
                    ),
                ],
                &["scope", "change"],
            )
        },
        plan: |input, _| {
            let scope = string(input, "scope").ok_or("scope is required")?;
            let change = change_of(input)?;
            if !["acknowledge", "restart"].contains(&change) {
                return Err("change is acknowledge or restart".to_owned());
            }
            let (rights, action) = control_of(scope)?;
            Ok(Draft {
                summary: format!("{change} the charge {scope}"),
                call: post(format!("/v1/user/charges/{}/{change}", encode(scope)), None),
                scope: rights,
                action,
            })
        },
    },
    WriteTool {
        typed: false,
        name: "propose_class_authorization_revoke",
        description: "Propose revoking a class authorisation of an Operation. Nothing changes \
                      until the person confirms it in the app. Needs approval.class.",
        schema: || {
            object(
                &[
                    operation(),
                    ("id", text("As class_authorizations lists it.")),
                ],
                &["operation_id", "id"],
            )
        },
        plan: |input, _| {
            let operation = id(input, "operation_id")?;
            let authorization = id(input, "id")?;
            Ok(on_operation(
                operation,
                "approval.class",
                delete(format!(
                    "/v1/user/operations/{}/class-authorizations/{}",
                    encode(operation),
                    encode(authorization)
                )),
                format!("Revoke class authorisation {authorization} in Operation {operation}"),
            ))
        },
    },
    WriteTool {
        typed: false,
        name: "propose_compartment_change",
        description: "Propose a change of a compartment: set its description, actions, floor \
                      and limits (put, body is the record, as record_form shows), remove it, \
                      cover a resource (put_cover) or uncover it, or read a subject in \
                      (put_read_in, optionally propagate) or out. Nothing changes until the \
                      person confirms it in the app. Needs compartment.manage on it (and \
                      access.manage to propagate a read-in).",
        schema: || {
            object(
                &[
                    ("id", text("The compartment.")),
                    (
                        "change",
                        choices(
                            &[
                                "put",
                                "remove",
                                "put_cover",
                                "remove_cover",
                                "put_read_in",
                                "remove_read_in",
                            ],
                            "What to do.",
                        ),
                    ),
                    ("body", body_schema("The record, for put.")),
                    (
                        "resource",
                        text("The resource a cover names, for put_cover and remove_cover."),
                    ),
                    (
                        "subject",
                        text("The subject read in or out, for put_read_in and remove_read_in."),
                    ),
                    (
                        "propagate",
                        json!({"type": "boolean", "description": "For put_read_in."}),
                    ),
                ],
                &["id", "change"],
            )
        },
        plan: |input, _| {
            let compartment = id(input, "id")?;
            let base = format!("/v1/user/compartments/{}", encode(compartment));
            let (call, summary) = match change_of(input)? {
                "put" => (put(base, Some(body_of(input)?)), "Set".to_owned()),
                "remove" => (delete(base), "Remove".to_owned()),
                "put_cover" => (
                    put(
                        format!("{base}/covers/{}", encode(id(input, "resource")?)),
                        None,
                    ),
                    format!(
                        "Cover {} (propagating to what lies under it) with",
                        id(input, "resource")?
                    ),
                ),
                "remove_cover" => (
                    delete(format!("{base}/covers/{}", encode(id(input, "resource")?))),
                    format!("Uncover {} from", id(input, "resource")?),
                ),
                "put_read_in" => {
                    let subject = id(input, "subject")?;
                    let propagate = input.get("propagate").and_then(Value::as_bool);
                    let reach = if propagate == Some(false) {
                        "propagate no: only the subject itself"
                    } else {
                        "propagate yes (the default when it is left out): what the subject \
                         reaches is read in as well"
                    };
                    (
                        put(
                            format!("{base}/read-in/{}", encode(subject)),
                            propagate.map(|propagate| json!({ "propagate": propagate })),
                        ),
                        format!("Read {subject} in ({reach}) to"),
                    )
                }
                "remove_read_in" => (
                    delete(format!("{base}/read-in/{}", encode(id(input, "subject")?))),
                    format!("Read {} out of", id(input, "subject")?),
                ),
                _ => return Err("unknown change".to_owned()),
            };
            Ok(Draft {
                summary: format!("{summary} compartment {compartment}"),
                call,
                scope: Scope::Resource(format!("compartment:{compartment}")),
                action: "compartment.manage",
            })
        },
    },
    WriteTool {
        typed: false,
        name: "propose_green_ink",
        description: "Propose the person's decision on a request waiting for green ink: approve, \
                      reject (with a reason), rework (a note back to the Agent), say (a message \
                      to the Agent, the request stays pending), answer (answers to a request's \
                      form), rearm (open an expired or rejected one again) or revoke an approval. \
                      Only the person signs: their Confirm is the signature, as theirs; you never do. body holds \
                      what the route takes (approve: note, option, answers, expires_in_secs; \
                      answer: answers; reject and revoke: reason; rework: note; say: text; \
                      rearm: note, expires_in_secs). Nothing changes until the person confirms \
                      it in the app. Needs approval.decide.",
        schema: || {
            object(
                &[
                    operation(),
                    ("request_id", text("As green_ink lists it.")),
                    (
                        "change",
                        choices(
                            &[
                                "approve", "answer", "reject", "rework", "say", "rearm", "revoke",
                            ],
                            "The decision.",
                        ),
                    ),
                    (
                        "body",
                        body_schema("What the route takes for that decision."),
                    ),
                ],
                &["operation_id", "request_id", "change"],
            )
        },
        plan: |input, _| {
            let operation = id(input, "operation_id")?;
            let request = id(input, "request_id")?;
            let change = change_of(input)?;
            if ![
                "approve", "answer", "reject", "rework", "say", "rearm", "revoke",
            ]
            .contains(&change)
            {
                return Err("unknown change".to_owned());
            }
            let body = match input.get("body") {
                Some(_) => body_of(input)?,
                None => json!({}),
            };
            Ok(on_operation(
                operation,
                "approval.decide",
                post(
                    format!(
                        "/v1/user/operations/{}/green-ink/{}/{change}",
                        encode(operation),
                        encode(request)
                    ),
                    Some(body.clone()),
                ),
                format!("{change} green ink request {request} in Operation {operation}: {body}"),
            ))
        },
    },
    WriteTool {
        typed: false,
        name: "propose_key_revoke",
        description: "Propose revoking one of the person's own API keys, by the id keys lists. \
                      Nothing changes until the person confirms it in the app; the route lets a \
                      person revoke their own keys and an account manager anyone's.",
        schema: || object(&[("id", text("The key."))], &["id"]),
        plan: |input, _| {
            let key = id(input, "id")?;
            Ok(Draft {
                summary: format!("Revoke API key {key}"),
                call: delete(format!("/v1/user/keys/{}", encode(key))),
                scope: Scope::Resource("config:accounts".to_owned()),
                action: ROUTE_DECIDES,
            })
        },
    },
    WriteTool {
        typed: false,
        name: "propose_agent_link_revoke",
        description: "Propose revoking one of the person's links to their own agents, by the \
                      link_id agent_links lists. Nothing changes until the person confirms it in \
                      the app; then the link closes and the tool tokens given to its agent are \
                      withdrawn at once. The route lets a person revoke their own links and an \
                      account manager anyone's.",
        schema: || object(&[("link_id", text("The link."))], &["link_id"]),
        plan: |input, _| {
            let link = id(input, "link_id")?;
            Ok(Draft {
                summary: format!("Revoke the link {link} to the person's own agent"),
                call: delete(format!("/v1/user/assistant/agent-links/{}", encode(link))),
                scope: Scope::Resource("config:assistant".to_owned()),
                action: ROUTE_DECIDES,
            })
        },
    },
    WriteTool {
        typed: false,
        name: "propose_agent_link_accept",
        description: "Propose confirming a pending link to the person's own agent, by the \
                      link_id agent_links lists, once the person has checked in the app that \
                      the peer ID is their relay's. A pending link connects and is given no \
                      tools; nothing changes until the person confirms the proposal.",
        schema: || object(&[("link_id", text("The link."))], &["link_id"]),
        plan: |input, _| {
            let link = id(input, "link_id")?;
            Ok(Draft {
                summary: format!("Confirm the pending link {link} to the person's own agent"),
                call: post(
                    format!("/v1/user/assistant/agent-links/{}/confirm", encode(link)),
                    None,
                ),
                scope: Scope::Resource("config:assistant".to_owned()),
                action: "assistant.own_agent",
            })
        },
    },
    WriteTool {
        typed: false,
        name: "propose_library_approval",
        description: "Propose approving a library a Station found, by the file and digest \
                      libraries shows and the trust to give it (body: {file, digest, trust}). \
                      The proposal previews what will change. The person's Confirm applies it \
                      if the library and the Station's record still match the preview. \
                      Needs plugin.manage and station.read.",
        schema: || {
            object(
                &[
                    ("station_id", text("The Station.")),
                    (
                        "body",
                        body_schema("{file, digest, trust}, as libraries shows them."),
                    ),
                ],
                &["station_id", "body"],
            )
        },
        plan: |input, _| {
            let station = id(input, "station_id")?;
            let given = body_of(input)?;
            let given = given.as_object().cloned().unwrap_or_default();
            // Only the gateway can supply the preview's revision, publisher and confirm flag.
            if let Some(field) = given
                .keys()
                .find(|key| !["file", "digest", "trust"].contains(&key.as_str()))
            {
                return Err(format!(
                    "body takes only file, digest and trust. Unexpected field {field:?}"
                ));
            }
            let (file, digest) = (id(&given, "file")?, id(&given, "digest")?);
            let trust = string(&given, "trust").ok_or("trust is required: pin or publisher")?;
            let admits = match trust {
                "pin" => "exactly these bytes",
                "publisher" => {
                    "any library for this file name that the same publisher key signs, not only \
                     these bytes"
                }
                _ => return Err("trust is pin or publisher".to_owned()),
            };
            Ok(Draft {
                summary: format!(
                    "Approve library {file} (digest {digest}) on Station {station} with \
                     trust {trust}, which admits {admits}."
                ),
                call: post(
                    format!("/v1/user/stations/{}/libraries/approve", encode(station)),
                    Some(json!({"file": file, "digest": digest, "trust": trust})),
                ),
                scope: Scope::Resource("config:plugin".to_owned()),
                action: "plugin.manage",
            })
        },
    },
    WriteTool {
        typed: false,
        name: "propose_mcp_tools",
        description: "Propose listing a configured MCP server's tools on a named Station. \
                      Only after the person confirms does the Station start the server's \
                      configured command, list its tools and stop it. Needs config.read on config:mcp.",
        schema: || {
            object(
                &[
                    ("name", text("The configured MCP server.")),
                    ("station_id", text("The Station that will start it.")),
                ],
                &["name", "station_id"],
            )
        },
        plan: |input, _| {
            let name = id(input, "name")?;
            let station = id(input, "station_id")?;
            if !ai6::ConfigScope::is_plain(station) {
                return Err("station_id is not a valid Station identifier".to_owned());
            }
            Ok(Draft {
                summary: format!(
                    "List tools for MCP server {name} on Station {station}. Confirming starts \
                     the server's configured command there, lists its tools and stops it"
                ),
                call: post(
                    format!("/v1/user/mcp/{}/tools", encode(name)),
                    Some(json!({"station_id": station})),
                ),
                scope: Scope::Resource("config:mcp".to_owned()),
                action: "config.read",
            })
        },
    },
    WriteTool {
        typed: false,
        name: "propose_mission_decision",
        description: "Propose a decision on a Mission: settle it with a reason (settle), \
                      withdraw it while it is queued (withdraw, optionally a note), rename its \
                      handle (rename), give a verdict (verdict, with note), decide a \
                      verification (verify: decision, reason, optionally amendment), ask for a \
                      probe (probe), or overrule a review gate (overrule: gate plan or output, \
                      decision as the review's panel offers, reason). Nothing changes until \
                      the person confirms it in the app. Needs mission.control (settle, \
                      withdraw, rename), mission.verify (verdict, verify, probe) or \
                      mission.review (overrule).",
        schema: || {
            object(
                &[
                    operation(),
                    (
                        "mission_id",
                        text("The Mission: its UID or any handle it had."),
                    ),
                    (
                        "change",
                        choices(
                            &[
                                "settle", "withdraw", "rename", "verdict", "verify", "probe",
                                "overrule",
                            ],
                            "What to do.",
                        ),
                    ),
                    ("reason", text("Why, for settle, verify and overrule.")),
                    ("note", text("For withdraw and verdict.")),
                    ("handle", text("The new handle, for rename.")),
                    ("verdict", text("For verdict.")),
                    ("decision", text("For verify and overrule.")),
                    ("amendment", text("For verify.")),
                    (
                        "gate",
                        choices(&["plan", "output"], "The review gate, for overrule."),
                    ),
                ],
                &["operation_id", "mission_id", "change"],
            )
        },
        plan: |input, _| {
            let operation = id(input, "operation_id")?;
            let mission = id(input, "mission_id")?;
            let base = format!(
                "/v1/user/operations/{}/missions/{}",
                encode(operation),
                encode(mission)
            );
            let optional = |name: &str, body: &mut Value| {
                if let Some(value) = string(input, name) {
                    body[name] = json!(value);
                }
            };
            let required = |name: &str| -> Result<Value, String> {
                string(input, name)
                    .filter(|value| !value.trim().is_empty())
                    .map(|value| json!(value))
                    .ok_or_else(|| format!("{name} is required"))
            };
            let change = change_of(input)?;
            let (path, body, action) = match change {
                "settle" => (
                    format!("{base}/settle"),
                    Some(json!({"reason": reason_of(input)?})),
                    "mission.control",
                ),
                "withdraw" => {
                    let mut body = json!({});
                    optional("note", &mut body);
                    (format!("{base}/withdraw"), Some(body), "mission.control")
                }
                "rename" => (
                    format!("{base}/rename"),
                    Some(json!({"handle": required("handle")?})),
                    "mission.control",
                ),
                "verdict" => {
                    let mut body = json!({"verdict": required("verdict")?});
                    optional("note", &mut body);
                    (format!("{base}/verdict"), Some(body), "mission.verify")
                }
                "verify" => {
                    let mut body = json!({
                        "decision": required("decision")?,
                        "reason": reason_of(input)?,
                    });
                    optional("amendment", &mut body);
                    (format!("{base}/verify"), Some(body), "mission.verify")
                }
                "probe" => (format!("{base}/probe"), None, "mission.verify"),
                "overrule" => {
                    let gate = string(input, "gate").ok_or("gate is required")?;
                    (
                        format!("{base}/reviews/{}/overrule", encode(gate)),
                        Some(
                            json!({"decision": required("decision")?, "reason": reason_of(input)?}),
                        ),
                        "mission.review",
                    )
                }
                _ => return Err("unknown change".to_owned()),
            };
            Ok(on_operation(
                operation,
                action,
                post(path, body),
                format!("{change} Mission {mission} in Operation {operation}"),
            ))
        },
    },
    WriteTool {
        typed: false,
        name: "propose_mission_delete",
        description: "Propose deleting settled Missions (done or failed) with everything the \
                      Registry keeps by them: their Runs, final reports, ledger, usage, \
                      reviews, linked issues and green ink requests. A handle is never given \
                      again and the audit log stays. Give one Mission or several; the card \
                      lists each. A Mission that is queued or working, or has a live Run, is \
                      refused when the person confirms. Nothing is deleted until the person \
                      confirms it in the app. Needs mission.delete on the Operation.",
        schema: || {
            object(
                &[
                    operation(),
                    (
                        "mission_ids",
                        super::strings("The Missions to delete: each a UID or any handle."),
                    ),
                ],
                &["operation_id", "mission_ids"],
            )
        },
        plan: |input, _| {
            let operation = id(input, "operation_id")?;
            let missions: Vec<String> = super::string_list(input, "mission_ids")
                .iter()
                .filter_map(|value| value.as_str().map(str::to_owned))
                .collect();
            if missions.is_empty() {
                return Err("mission_ids is required: at least one Mission".to_owned());
            }
            for mission in &missions {
                if !ai6::directorates::section_00::assistant::valid_identity(mission) {
                    return Err("mission_ids holds an identifier that is not valid".to_owned());
                }
            }
            let what = "its Runs, final reports, ledger, usage, reviews, linked issues and \
                        green ink requests";
            let base = format!("/v1/user/operations/{}/missions", encode(operation));
            let (call, summary) = if let [mission] = missions.as_slice() {
                (
                    delete(format!("{base}/{}", encode(mission))),
                    format!(
                        "Delete Mission {mission} in Operation {operation}: {what} go with it, \
                         and its handle is never given again"
                    ),
                )
            } else {
                (
                    post(
                        format!("{base}/delete"),
                        Some(json!({"missions": missions})),
                    ),
                    format!(
                        "Delete {} Missions in Operation {operation}: {}. For each, {what} go \
                         with it, and its handle is never given again",
                        missions.len(),
                        missions.join(", ")
                    ),
                )
            };
            Ok(on_operation(operation, "mission.delete", call, summary))
        },
    },
    WriteTool {
        typed: false,
        name: "propose_run_delete",
        description: "Propose deleting an ended or lost Run (by its AI6 ID, as a Mission's \
                      history shows it) with its final report, harness context and share of \
                      its Mission's usage; the Mission stays. A live Run is refused when the \
                      person confirms. Nothing is deleted until the person confirms it in the \
                      app. Needs run.delete on the Run's Operation.",
        schema: || {
            object(
                &[operation(), ("run_id", text("The Run's AI6 ID."))],
                &["operation_id", "run_id"],
            )
        },
        plan: |input, _| {
            let operation = id(input, "operation_id")?;
            let run = id(input, "run_id")?;
            Ok(on_operation(
                operation,
                "run.delete",
                delete(format!("/v1/user/runs/{}", encode(run))),
                format!(
                    "Delete Run {run} of Operation {operation}: its final report, harness \
                     context and share of its Mission's usage go with it; the Mission stays"
                ),
            ))
        },
    },
    WriteTool {
        typed: false,
        name: "propose_mission_backfill",
        description: "Propose recovering an Operation's historical Mission Reports and links \
                      from the Registry: closed Reports filed from finished Missions' retained \
                      final messages, and Mission links restored on older Reports. Safe to run \
                      again, since a second run files nothing new; each run is audited. Nothing \
                      changes until the person confirms it in the app. Needs mission.control \
                      on the Operation.",
        schema: || object(&[operation()], &["operation_id"]),
        plan: |input, _| {
            let operation = id(input, "operation_id")?;
            Ok(on_operation(
                operation,
                "mission.control",
                post(
                    format!(
                        "/v1/user/operations/{}/missions/backfill",
                        encode(operation)
                    ),
                    None,
                ),
                format!("Backfill the historical Mission Reports of Operation {operation}"),
            ))
        },
    },
    WriteTool {
        typed: false,
        name: "propose_oo_preferences",
        description: "Propose replacing the person's own Outer Office preferences (theme, \
                      wallpaper, polling, page sizes and the other [oo] settings, as the \
                      oo_preferences tool shows them). The route replaces the whole record, so \
                      send the complete object: read oo_preferences first and change only what \
                      the person asked for. The card shows each changed field before and \
                      after; nothing changes until the person confirms it in the app. \
                      [oo.assets] is the deployment's and is refused.",
        schema: || {
            object(
                &[(
                    "body",
                    body_schema("The person's whole [oo] settings, as oo_preferences shows them."),
                )],
                &["body"],
            )
        },
        plan: |input, _| {
            let body = body_of(input)?;
            // The route checks the same at Confirm; refusing here keeps a bad proposal off the card.
            ai6::directorates::registry::oo_preferences::OoPreferences::from_json(body.clone())?;
            Ok(Draft {
                summary: "Replace the person's Outer Office preferences".to_owned(),
                call: put("/v1/user/oo-preferences".to_owned(), Some(body)),
                scope: Scope::Resource("config:accounts".to_owned()),
                action: ROUTE_DECIDES,
            })
        },
    },
    WriteTool {
        typed: false,
        name: "propose_pool_change",
        description: "Propose a change of an account pool: lift an account's provider limit \
                      (clear_limit), ask for a fresh read of its usage (read_usage), forget its \
                      login, or add or remove a Station its login is kept on. Without \
                      operation_id, clear_limit is on your own Moneypenny's pools. Nothing \
                      changes until the person confirms it in the app. Needs pool.manage on the \
                      Operation (pool.read for read_usage; config.manage on her settings for \
                      her own pools).",
        schema: || {
            object(
                &[
                    (
                        "operation_id",
                        text("The Operation; leave it out for your own pools (clear_limit)."),
                    ),
                    ("pool", text("The pool.")),
                    ("account", text("The account in it.")),
                    (
                        "change",
                        choices(
                            &[
                                "clear_limit",
                                "read_usage",
                                "forget_login",
                                "add_login_station",
                                "remove_login_station",
                            ],
                            "What to do.",
                        ),
                    ),
                    ("station", text("The Station, for the login's Stations.")),
                    (
                        "body",
                        body_schema("What add_login_station takes, as pools shows it."),
                    ),
                ],
                &["pool", "account", "change"],
            )
        },
        plan: |input, _| {
            let pool = id(input, "pool")?;
            let account = id(input, "account")?;
            let change = change_of(input)?;
            let tail = format!("{}/{}", encode(pool), encode(account));
            let Some(operation) = optional_id(input, "operation_id")? else {
                if change != "clear_limit" {
                    return Err("operation_id is required for that change".to_owned());
                }
                return Ok(Draft {
                    summary: format!("Lift the limit of account {pool}/{account} of her pools"),
                    call: post(format!("/v1/user/assistant/pools/{tail}/clear-limit"), None),
                    scope: Scope::Resource("config:assistant".to_owned()),
                    action: "config.manage",
                });
            };
            let base = format!("/v1/user/operations/{}/pools/{tail}", encode(operation));
            let (call, action) = match change {
                "clear_limit" => (post(format!("{base}/clear-limit"), None), "pool.manage"),
                "read_usage" => (post(format!("{base}/usage"), None), "pool.read"),
                "forget_login" => (delete(format!("{base}/login")), "pool.manage"),
                "add_login_station" => {
                    let given = body_of(input)?;
                    let given = given.as_object().cloned().unwrap_or_default();
                    if let Some(field) = given.keys().find(|key| key.as_str() != "station") {
                        return Err(format!("body takes station, not {field:?}"));
                    }
                    let station = id(&given, "station")?.to_owned();
                    return Ok(on_operation(
                        operation,
                        "pool.manage",
                        post(
                            format!("{base}/login/stations"),
                            Some(json!({ "station": station })),
                        ),
                        format!(
                            "Copy the model login of account {pool}/{account} to Station \
                             {station} in Operation {operation}: a Station that holds it seals \
                             a copy to {station} at its next check-in"
                        ),
                    ));
                }
                "remove_login_station" => (
                    delete(format!(
                        "{base}/login/stations/{}",
                        encode(id(input, "station")?)
                    )),
                    "pool.manage",
                ),
                _ => return Err("unknown change".to_owned()),
            };
            Ok(on_operation(
                operation,
                action,
                call,
                format!("{change} for account {pool}/{account} in Operation {operation}"),
            ))
        },
    },
    WriteTool {
        typed: false,
        name: "propose_report_change",
        description: "Propose a change of a Report: reopen it (reopen, with a reason), set its \
                      markings (mark, body {classification, handling, compartments, tearline}), \
                      assess it (assess, body {assessment, reason, ...} as the Reports page \
                      takes it), or grant or revoke a person's clearance (grant_clearance, \
                      with subject and classification; revoke_clearance). The Report's scope \
                      is read from the Report. Nothing changes until the person confirms \
                      it in the app. Needs mission.control on its Operation (station.configure \
                      on a Station or M) and reading its content; access.manage for clearances.",
        schema: || {
            object(
                &[
                    (
                        "change",
                        choices(
                            &[
                                "reopen",
                                "mark",
                                "assess",
                                "grant_clearance",
                                "revoke_clearance",
                            ],
                            "What to do.",
                        ),
                    ),
                    ("id", text("The Report, for reopen, mark and assess.")),
                    ("reason", text("Why, for reopen.")),
                    ("body", body_schema("The markings or the assessment.")),
                    ("subject", text("Whose clearance, for the clearances.")),
                    ("classification", text("For grant_clearance.")),
                ],
                &["change"],
            )
        },
        plan: |input, _| {
            let change = change_of(input)?;
            let report = || -> Result<String, String> {
                Ok(format!("/v1/reports/{}", encode(id(input, "id")?)))
            };
            let clearance = |input: &Map<String, Value>| -> Result<String, String> {
                Ok(format!(
                    "/v1/reports/clearances/{}",
                    encode(id(input, "subject")?)
                ))
            };
            if change.ends_with("_clearance") {
                let (call, summary) = if change == "grant_clearance" {
                    let level =
                        string(input, "classification").ok_or("classification is required")?;
                    (
                        put(clearance(input)?, Some(json!({"classification": level}))),
                        format!("Grant {} the clearance {level}", id(input, "subject")?),
                    )
                } else {
                    (
                        delete(clearance(input)?),
                        format!("Revoke the clearance of {}", id(input, "subject")?),
                    )
                };
                return Ok(Draft {
                    summary,
                    call,
                    scope: Scope::Resource("config:reports".to_owned()),
                    action: "access.manage",
                });
            }
            // Whose control the change needs is read from the Report as the person is proposing it
            // ([`super::resolve`]), never taken from what she says; until then nothing is held that
            // anyone has.
            let (rights, action) = (
                Scope::Resource("report:scope-not-read".to_owned()),
                "mission.control",
            );
            let (call, summary) = match change {
                "reopen" => (
                    post(
                        format!("{}/reopen", report()?),
                        Some(json!({"reason": reason_of(input)?})),
                    ),
                    "Reopen",
                ),
                "mark" => (
                    put(format!("{}/markings", report()?), Some(body_of(input)?)),
                    "Mark",
                ),
                "assess" => (
                    put(format!("{}/assessment", report()?), Some(body_of(input)?)),
                    "Assess",
                ),
                _ => return Err("unknown change".to_owned()),
            };
            Ok(Draft {
                summary: format!("{summary} Report {}", id(input, "id")?),
                call,
                scope: rights,
                action,
            })
        },
    },
    WriteTool {
        typed: false,
        name: "propose_resources_apply",
        description: "Propose applying several roster records at once (records: a list of \
                      {kind, key, definition}; kind is operations, agents, roles, covers or \
                      assistant, as propose_roster_edit takes them), all or none, at most as \
                      many as the deployment allows. The proposal shows what each record would \
                      create or change and what it loosens. Nothing changes until the person \
                      confirms it in the app. Needs roster.manage.",
        schema: || {
            object(
                &[(
                    "records",
                    json!({"type": "array", "description": "The records.",
                           "items": {"type": "object"}}),
                )],
                &["records"],
            )
        },
        plan: |input, _| {
            let records = input
                .get("records")
                .and_then(Value::as_array)
                .filter(|records| !records.is_empty())
                .ok_or("records is a list of at least one record")?;
            for (index, record) in records.iter().enumerate() {
                let at = format!("records[{index}]");
                let record = record
                    .as_object()
                    .ok_or_else(|| format!("{at} is an object"))?;
                if let Some(field) = record
                    .keys()
                    .find(|key| !["kind", "key", "definition"].contains(&key.as_str()))
                {
                    return Err(format!("{at} has no field {field:?}"));
                }
                let kind =
                    string(record, "kind").ok_or_else(|| format!("{at}.kind is required"))?;
                if !ROSTER_KINDS.contains(&kind) {
                    return Err(format!(
                        "{at}.kind is one of {}, not {kind:?}",
                        ROSTER_KINDS.join(", ")
                    ));
                }
                id(record, "key").map_err(|reason| format!("{at}.{reason}"))?;
                if !record.get("definition").is_some_and(Value::is_object) {
                    return Err(format!("{at}.definition is an object"));
                }
                if kind == "assistant" {
                    assistant_record(record).map_err(|reason| format!("{at}: {reason}"))?;
                }
            }
            Ok(Draft {
                summary: format!("Apply {} roster records at once", records.len()),
                call: post(
                    "/v1/user/resources/apply".to_owned(),
                    Some(json!({ "records": records })),
                ),
                scope: Scope::Resource("config:roster".to_owned()),
                action: "roster.manage",
            })
        },
    },
    WriteTool {
        typed: false,
        name: "propose_sleeper",
        description: "Propose acting on an Operation's Sleeper: authorize its current \
                      definition, revoke that, fire it now (optionally superseding a Run in \
                      flight), or disable or enable it. Nothing changes until the person \
                      confirms it in the app. Needs mission.control.",
        schema: || {
            object(
                &[
                    operation(),
                    ("name", text("The Sleeper, as sleepers lists it.")),
                    (
                        "change",
                        choices(
                            &["authorize", "revoke", "fire", "disable", "enable"],
                            "What to do.",
                        ),
                    ),
                    (
                        "supersede",
                        json!({"type": "boolean",
                               "description": "For fire: replace a Run still in flight."}),
                    ),
                ],
                &["operation_id", "name", "change"],
            )
        },
        plan: |input, _| {
            let operation = id(input, "operation_id")?;
            let name = id(input, "name")?;
            let change = change_of(input)?;
            if !["authorize", "revoke", "fire", "disable", "enable"].contains(&change) {
                return Err("unknown change".to_owned());
            }
            let body = (change == "fire").then(|| {
                json!({"supersede": input.get("supersede").and_then(Value::as_bool).unwrap_or(false)})
            });
            Ok(on_operation(
                operation,
                "mission.control",
                post(
                    format!(
                        "/v1/user/operations/{}/sleepers/{}/{change}",
                        encode(operation),
                        encode(name)
                    ),
                    body,
                ),
                format!("{change} Sleeper {name} in Operation {operation}"),
            ))
        },
    },
];
