//! `ai6ctl compartments`: need-to-know access across Operations, through the gateway's routes. A
//! refusal prints the gateway's reason.

use ai6::directorates::registry::products::MissionProduct;
use ai6::wire::compartments::{
    Bound, CompartmentBody, CompartmentView, EntryBody, EntryView, LimitName, StoredLimits,
    Unbounded,
};
use clap::Subcommand;
use reqwest::{Client, Method, Url};
use serde::Serialize;

use crate::access::{exchange_typed, exchange_unit, joined, url};
use crate::plain;

#[derive(Debug, Subcommand)]
pub(crate) enum CompartmentsCommand {
    /// Show one compartment: what it grants, its covers and who is read in, leaving out what
    /// you may not see.
    Show {
        /// Its ID.
        id: String,
    },
    /// Make a compartment or change its settings (needs compartment.manage). What is not named
    /// stays as it is.
    Set {
        /// Its ID, a codeword by convention.
        id: String,
        /// What it is for.
        #[arg(long)]
        description: Option<String>,
        /// What it grants, comma separated: mission.status, mission.read, product.read,
        /// cable.send, cable.read, mission.propose.
        #[arg(long, value_delimiter = ',')]
        actions: Option<Vec<String>>,
        /// The clearance a Run needs for it to apply: desk, field or 00.
        #[arg(long)]
        min_clearance: Option<String>,
        /// The most recipients of one Cable, or `none`.
        #[arg(long)]
        max_fanout: Option<String>,
    },
    /// Cover an Operation or a Mission (needs compartment.manage, and compartment.cover on the
    /// Operation).
    Cover {
        /// Its ID.
        id: String,
        /// operation:ID or mission:ID.
        resource: String,
        /// Leave out the Operations under it.
        #[arg(long)]
        no_propagate: bool,
    },
    /// Stop covering it (needs compartment.manage, or compartment.cover on the Operation).
    Uncover {
        /// Its ID.
        id: String,
        /// operation:ID or mission:ID.
        resource: String,
    },
    /// Read a subject in (needs compartment.manage; a person, group or account also access.manage).
    ReadIn {
        /// Its ID.
        id: String,
        /// person:, group:, account:, operation:, mission: or agent:, then its name.
        subject: String,
        /// For an Operation: leave out the Operations under it.
        #[arg(long)]
        no_propagate: bool,
    },
    /// Read a subject out (needs compartment.manage).
    ReadOut {
        /// Its ID.
        id: String,
        /// The subject as it was read in.
        subject: String,
    },
    /// Delete a compartment (needs compartment.manage).
    Remove {
        /// Its ID.
        id: String,
    },
}

/// `value` as compact JSON.
fn json(value: &impl Serialize) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

fn entries(entries: &[EntryView]) -> Vec<String> {
    entries
        .iter()
        .map(|entry| {
            let reach = if entry.propagate {
                ""
            } else {
                " (this one only)"
            };
            format!("{}{reach}", plain(&entry.entry))
        })
        .collect()
}

fn print_compartment(view: &CompartmentView) {
    println!("compartment\t{}", plain(&view.id));
    println!("description\t{}", plain(&view.description));
    println!("actions\t{}", joined(&view.actions));
    if let Some(floor) = &view.min_clearance {
        println!("min_clearance\t{}", plain(floor));
    }
    for (name, bound) in view.limits.iter().flat_map(StoredLimits::iter) {
        println!("limit\t{}\t{}", name.as_str(), plain(&json(bound)));
    }
    for weakening in &view.weakenings {
        println!("weakening\t{}", plain(weakening));
    }
    for cover in entries(&view.covers) {
        println!("cover\t{cover}");
    }
    for read_in in entries(&view.read_in) {
        println!("read_in\t{read_in}");
    }
}

/// The route of a compartment, or of one of its covers or read-ins.
fn address(server: &Url, id: &str, tail: &[&str]) -> Result<Url, String> {
    let mut segments = vec!["compartments", id];
    segments.extend(tail);
    url(server, &segments)
}

/// What `ai6ctl compartments` does: with no command, lists what the person may read.
pub(crate) async fn run(
    client: &Client,
    server: &Url,
    token: &str,
    command: Option<CompartmentsCommand>,
) -> Result<(), String> {
    let entry = |propagate: bool| EntryBody {
        propagate: Some(propagate),
    };
    match command {
        None => {
            let listed: Vec<CompartmentView> = exchange_typed(
                client,
                token,
                Method::GET,
                url(server, &["compartments"])?,
                None,
                None::<&()>,
            )
            .await?;
            println!("COMPARTMENT\tACTIONS\tCOVERS\tREAD_IN");
            for view in &listed {
                println!(
                    "{}\t{}\t{}\t{}",
                    plain(&view.id),
                    joined(&view.actions),
                    entries(&view.covers).join(","),
                    entries(&view.read_in).join(","),
                );
            }
        }
        Some(CompartmentsCommand::Show { id }) => {
            let view: CompartmentView = exchange_typed(
                client,
                token,
                Method::GET,
                address(server, &id, &[])?,
                None,
                None::<&()>,
            )
            .await?;
            print_compartment(&view);
        }
        Some(CompartmentsCommand::Set {
            id,
            description,
            actions,
            min_clearance,
            max_fanout,
        }) => {
            // A new compartment has nothing to read; an edit keeps what is not named.
            let current: Option<CompartmentView> = exchange_typed(
                client,
                token,
                Method::GET,
                address(server, &id, &[])?,
                None,
                None::<&()>,
            )
            .await
            .ok();
            let mut limits = current
                .as_ref()
                .and_then(|current| current.limits.clone())
                .unwrap_or_default();
            if let Some(bound) = max_fanout {
                limits.set(
                    LimitName::MaxFanout,
                    match bound.parse::<u64>() {
                        Ok(count) => Bound::Count(count),
                        Err(_) if bound == "none" => Bound::Unbounded(Unbounded::None),
                        Err(_) => {
                            return Err("--max-fanout takes a number or none".to_owned());
                        }
                    },
                );
            }
            let body = CompartmentBody {
                description: description.unwrap_or_else(|| {
                    current
                        .as_ref()
                        .map_or_else(String::new, |current| plain(&current.description))
                }),
                actions: actions.unwrap_or_else(|| {
                    current
                        .as_ref()
                        .map_or_else(Vec::new, |current| current.actions.clone())
                }),
                limits,
                min_clearance: min_clearance
                    .or_else(|| current.and_then(|current| current.min_clearance)),
            };
            exchange_unit(
                client,
                token,
                Method::PUT,
                address(server, &id, &[])?,
                Some(&body),
            )
            .await?;
            println!("{}: saved", plain(&id));
        }
        Some(CompartmentsCommand::Cover {
            id,
            resource,
            no_propagate,
        }) => {
            exchange_unit(
                client,
                token,
                Method::PUT,
                address(server, &id, &["covers", &resource])?,
                Some(&entry(!no_propagate)),
            )
            .await?;
            println!("{}: covers {}", plain(&id), plain(&resource));
        }
        Some(CompartmentsCommand::Uncover { id, resource }) => {
            exchange_unit(
                client,
                token,
                Method::DELETE,
                address(server, &id, &["covers", &resource])?,
                None::<&()>,
            )
            .await?;
            println!("{}: no longer covers {}", plain(&id), plain(&resource));
        }
        Some(CompartmentsCommand::ReadIn {
            id,
            subject,
            no_propagate,
        }) => {
            exchange_unit(
                client,
                token,
                Method::PUT,
                address(server, &id, &["read-in", &subject])?,
                Some(&entry(!no_propagate)),
            )
            .await?;
            println!("{}: {} read in", plain(&id), plain(&subject));
        }
        Some(CompartmentsCommand::ReadOut { id, subject }) => {
            exchange_unit(
                client,
                token,
                Method::DELETE,
                address(server, &id, &["read-in", &subject])?,
                None::<&()>,
            )
            .await?;
            println!("{}: {} read out", plain(&id), plain(&subject));
        }
        Some(CompartmentsCommand::Remove { id }) => {
            exchange_unit(
                client,
                token,
                Method::DELETE,
                address(server, &id, &[])?,
                None::<&()>,
            )
            .await?;
            println!("{}: removed", plain(&id));
        }
    }
    Ok(())
}

/// `ai6ctl missions products M`: what a Mission produced.
pub(crate) async fn products(
    client: &Client,
    server: &Url,
    token: &str,
    mission: &str,
) -> Result<(), String> {
    let mut address = server.clone();
    address
        .path_segments_mut()
        .map_err(|_| "Universal Exports URL cannot contain path segments".to_owned())?
        .extend(["v1", "missions", mission, "products"]);
    let answer: MissionProduct =
        exchange_typed(client, token, Method::GET, address, None, None::<&()>).await?;
    println!("mission\t{}", plain(&answer.mission));
    if let Some(operation) = &answer.operation {
        println!("operation\t{}", plain(operation));
    }
    println!("state\t{}", plain(&answer.state));
    for (key, value) in [("role", &answer.role), ("agent", &answer.agent)] {
        if let Some(value) = value {
            println!("{key}\t{}", plain(value));
        }
    }
    println!("created\t{}", plain(&answer.created));
    if let Some(blocked) = &answer.blocked {
        println!("blocked\t{}", plain(blocked));
    }
    println!("attempts\t{}", answer.attempts);
    if let Some(outcome) = &answer.outcome_untrusted {
        println!("outcome.state\t{}", plain(&json(&outcome.state)));
        if let Some(branch) = &outcome.branch {
            println!("outcome.branch\t{}", plain(&json(branch)));
        }
        if let Some(reason) = &outcome.reason {
            println!("outcome.reason\t{}", plain(&json(reason)));
        }
        if let Some(summary) = &outcome.summary {
            println!("outcome.summary\t{}", plain(&json(summary)));
        }
    }
    if let Some(report) = &answer.cx_report_untrusted {
        println!("cx_report\t{}", plain(report));
    }
    if let Some(refs) = &answer.refs {
        if let Some(branch) = &refs.branch {
            println!("ref.branch\t{}", plain(&json(branch)));
        }
        if let Some(commit) = &refs.commit {
            println!("ref.commit\t{}", plain(&json(commit)));
        }
    }
    Ok(())
}
