//! `ai6ctl missions delete` and `ai6ctl runs delete`: delete settled Missions and Runs through
//! the gateway, which checks `mission.delete` or `run.delete`, audits each delete before it is
//! made and leaves the audit log alone.
//!
//! One Mission is named and deleted. The bulk form lists what a filter matches and deletes
//! nothing without `--yes`.

use reqwest::{Client, Method, Url};
use serde_json::Value;

use crate::access::{exchange, text};

/// What a bulk delete selects: an Operation's Missions whose brief is in `state`, and with
/// `no_runs` only those with no Run record.
pub(crate) struct Selection<'a> {
    pub(crate) operation: &'a str,
    pub(crate) state: &'a str,
    pub(crate) no_runs: bool,
}

fn path(server: &Url, segments: &[&str], query: &[(&str, String)]) -> Result<Url, String> {
    let mut url = server.clone();
    url.path_segments_mut()
        .map_err(|_| "Universal Exports URL cannot contain path segments".to_owned())?
        .extend(segments);
    if !query.is_empty() {
        url.query_pairs_mut()
            .extend_pairs(query.iter().map(|(name, value)| (*name, value.as_str())));
    }
    Ok(url)
}

/// What went, as `kind=count` pairs.
fn removed(answer: &Value) -> String {
    answer["removed"]
        .as_object()
        .map(|counts| {
            counts
                .iter()
                .map(|(kind, count)| format!("{kind}={count}"))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default()
}

/// Deletes the Mission `mission` of `operation`, and prints what went.
pub(crate) async fn delete_mission(
    client: &Client,
    server: &Url,
    token: &str,
    (operation, mission): (&str, &str),
    if_revision: Option<u64>,
) -> Result<(), String> {
    let query: Vec<_> = if_revision
        .map(|revision| ("if_revision", revision.to_string()))
        .into_iter()
        .collect();
    let url = path(
        server,
        &["v1", "user", "operations", operation, "missions", mission],
        &query,
    )?;
    let answer = exchange(client, token, Method::DELETE, url, None, None).await?;
    println!("deleted {}: {}", text(&answer["handle"]), removed(&answer));
    Ok(())
}

/// Deletes the Run `run` and prints what went.
pub(crate) async fn delete_run(
    client: &Client,
    server: &Url,
    token: &str,
    run: &str,
    if_revision: Option<u64>,
) -> Result<(), String> {
    let query: Vec<_> = if_revision
        .map(|revision| ("if_revision", revision.to_string()))
        .into_iter()
        .collect();
    let url = path(server, &["v1", "user", "runs", run], &query)?;
    let answer = exchange(client, token, Method::DELETE, url, None, None).await?;
    println!(
        "deleted run {} of {}: {}",
        text(&answer["run_id"]),
        text(&answer["handle"]),
        removed(&answer)
    );
    Ok(())
}

/// Lists the Missions `selection` matches and, with `yes`, deletes them one by one. A Mission
/// that cannot be deleted is reported and does not stop the rest; the command then fails.
pub(crate) async fn delete_matching(
    client: &Client,
    server: &Url,
    token: &str,
    selection: &Selection<'_>,
    yes: bool,
) -> Result<(), String> {
    let url = path(
        server,
        &["v1", "missions", "search"],
        &[
            ("operation", selection.operation.to_owned()),
            ("state", selection.state.to_owned()),
        ],
    )?;
    let found = exchange(client, token, Method::GET, url, None, None).await?;
    let matched: Vec<&Value> = found["missions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|mission| !selection.no_runs || mission["runs"].as_u64() == Some(0))
        .collect();
    for mission in &matched {
        println!(
            "{}\t{}\t{} runs\t{}",
            if yes { "delete" } else { "would delete" },
            text(&mission["handle"]),
            mission["runs"],
            text(&mission["title"])
        );
    }
    if found["more"] == true {
        println!("more matched than this page lists; run it again after these are deleted");
    }
    if !yes {
        println!(
            "{} Missions match; nothing was deleted. Pass --yes to delete them",
            matched.len()
        );
        return Ok(());
    }
    let mut failed = 0;
    for mission in &matched {
        let (id, handle) = (text(&mission["mission_id"]), text(&mission["handle"]));
        if let Err(error) =
            delete_mission(client, server, token, (selection.operation, &id), None).await
        {
            failed += 1;
            eprintln!("{handle}: {error}");
        }
    }
    if failed > 0 {
        return Err(format!(
            "{failed} of {} Missions were not deleted",
            matched.len()
        ));
    }
    Ok(())
}

/// Lists the Missions the Operation's retention makes due and, with `yes`, deletes them as
/// the Station's own pass would: at most the Operation's per-pass maximum, oldest first.
pub(crate) async fn purge_due(
    client: &Client,
    server: &Url,
    token: &str,
    operation: &str,
    yes: bool,
) -> Result<(), String> {
    let url = path(
        server,
        &["v1", "user", "operations", operation, "missions", "purge"],
        &[],
    )?;
    let body = serde_json::json!({"dry_run": !yes});
    let answer = exchange(client, token, Method::POST, url, None, Some(body)).await?;
    let due: &[Value] = answer["due"].as_array().map_or(&[], Vec::as_slice);
    let mut failed = 0;
    for mission in due {
        let id = text(&mission["mission_id"]);
        let outcome = answer["attempts"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|attempt| text(&attempt["mission"]) == id);
        match outcome {
            Some(attempt) if attempt["deleted"].is_object() => {
                println!(
                    "deleted {}: {}",
                    text(&mission["handle"]),
                    removed(&attempt["deleted"])
                );
            }
            Some(attempt) => {
                failed += 1;
                eprintln!("{}: {}", text(&mission["handle"]), text(&attempt["error"]));
            }
            None => println!("would delete\t{}\t{id}", text(&mission["handle"])),
        }
    }
    if answer["more"] == true {
        println!("more are due than one pass takes; run it again after these are deleted");
    }
    if !yes {
        println!(
            "{} Missions are due after {}s; nothing was deleted. Pass --yes to delete them",
            due.len(),
            answer["kept_for_secs"]
        );
    }
    if failed > 0 {
        return Err(format!(
            "{failed} of {} Missions were not deleted",
            due.len()
        ));
    }
    Ok(())
}
