//! `ai6ctl missions delete` and `ai6ctl runs delete`: delete settled Missions and Runs through
//! the gateway, which checks `mission.delete` or `run.delete`, audits each delete before it is
//! made and leaves the audit log alone.
//!
//! One Mission is named and deleted. The bulk form lists what a filter matches and deletes
//! nothing without `--yes`.

use ai6::wire::purge::{Deleted, MissionSearchPage, PurgeRequest, Purged};
use reqwest::{Client, Method, Url};

use crate::access::exchange_typed;
use crate::plain;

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
fn removed(answer: &Deleted) -> String {
    answer
        .removed
        .iter()
        .map(|(kind, count)| format!("{kind}={count}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn label(value: Option<&str>) -> String {
    plain(value.unwrap_or_default())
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
    let answer: Deleted =
        exchange_typed(client, token, Method::DELETE, url, None, None::<&()>).await?;
    println!(
        "deleted {}: {}",
        label(answer.handle.as_deref()),
        removed(&answer)
    );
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
    let answer: Deleted =
        exchange_typed(client, token, Method::DELETE, url, None, None::<&()>).await?;
    println!(
        "deleted run {} of {}: {}",
        label(answer.run_id.as_deref()),
        label(answer.handle.as_deref()),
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
    let found: MissionSearchPage =
        exchange_typed(client, token, Method::GET, url, None, None::<&()>).await?;
    let matched: Vec<_> = found
        .missions
        .iter()
        .filter(|mission| !selection.no_runs || mission.runs == 0)
        .collect();
    for mission in &matched {
        println!(
            "{}\t{}\t{} runs\t{}",
            if yes { "delete" } else { "would delete" },
            plain(&mission.handle),
            mission.runs,
            plain(&mission.title)
        );
    }
    if found.more {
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
        let id = plain(&mission.mission_id);
        let handle = plain(&mission.handle);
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
    let body = PurgeRequest { dry_run: !yes };
    let answer: Purged =
        exchange_typed(client, token, Method::POST, url, None, Some(&body)).await?;
    let mut failed = 0;
    for mission in &answer.due {
        let id = plain(&mission.mission_id);
        let handle = plain(&mission.handle);
        let outcome = answer
            .attempts
            .iter()
            .find(|attempt| attempt.mission == mission.mission_id);
        match outcome {
            Some(attempt) => {
                if let Some(deleted) = &attempt.deleted {
                    println!("deleted {handle}: {}", removed(deleted));
                } else {
                    failed += 1;
                    eprintln!("{handle}: {}", label(attempt.error.as_deref()));
                }
            }
            None => println!("would delete\t{handle}\t{id}"),
        }
    }
    if answer.more {
        println!("more are due than one pass takes; run it again after these are deleted");
    }
    if !yes {
        println!(
            "{} Missions are due after {}s; nothing was deleted. Pass --yes to delete them",
            answer.due.len(),
            answer.kept_for_secs
        );
    }
    if failed > 0 {
        return Err(format!(
            "{failed} of {} Missions were not deleted",
            answer.due.len()
        ));
    }
    Ok(())
}
