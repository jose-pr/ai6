//! `ai6ctl run secret-prompts list|claim|release`: who holds a Run's secret prompts, claiming them
//! with a device chain, and letting go.
//!
//! The gateway checks the chain against the root it pins and that the chain names the signed-in
//! person. What the Agent asks, and what is answered, is not shown or read here: a frontend that
//! holds the device's key does that.

use ai6::wire::secret_prompts::{
    ClaimRequest, ClaimView, DeviceChainDocument, PromptsView, WantedRun,
};
use reqwest::{Client, Method, Url};

use crate::access::exchange_typed;
use crate::plain;

fn path(server: &Url, segments: &[&str]) -> Result<Url, String> {
    let mut url = server.clone();
    url.path_segments_mut()
        .map_err(|_| "Universal Exports URL cannot contain path segments".to_owned())?
        .extend(segments);
    Ok(url)
}

fn claimant(claim: &ClaimView) -> String {
    let mut may = Vec::new();
    if claim.capability.request {
        may.push("answer requests");
    }
    if claim.capability.show {
        may.push("be shown secrets");
    }
    format!(
        "{} on {} (generation {}, seen {:.0}, certificate until {:.0}, may {}){}",
        plain(&claim.person),
        plain(&claim.device),
        claim.generation,
        claim.seen,
        claim.not_after,
        may.join(" and "),
        if claim.yours { ", yours" } else { "" },
    )
}

fn show(view: &PromptsView) {
    println!("run {} of {}", plain(&view.run_id), plain(&view.operation));
    match &view.claim {
        Some(claim) => println!("held by {}", claimant(claim)),
        None => println!("held by no one (generation {})", view.generation),
    }
    if let Some(wanted) = &view.wanted {
        println!("an Agent asked at {:.0} and no one answered", wanted.at);
    }
    println!("{} waiting, {} for you", view.pending, view.prompts.len());
}

/// Lists the Runs an Agent waits on a person for (no `run`), or shows one Run's prompts.
pub(crate) async fn list(
    client: &Client,
    server: &Url,
    token: &str,
    run: Option<&str>,
) -> Result<(), String> {
    match run {
        None => {
            let url = path(server, &["v1", "user", "secret-prompts"])?;
            let runs: Vec<WantedRun> =
                exchange_typed(client, token, Method::GET, url, None, None::<&()>).await?;
            for wanted in &runs {
                println!(
                    "{}\t{}\t{:.0}",
                    plain(&wanted.run_id),
                    plain(&wanted.operation),
                    wanted.at
                );
            }
            if runs.is_empty() {
                println!("no Run is waiting on you");
            }
        }
        Some(run) => {
            let url = path(server, &["v1", "user", "runs", run, "secret-prompts"])?;
            let view: PromptsView =
                exchange_typed(client, token, Method::GET, url, None, None::<&()>).await?;
            show(&view);
        }
    }
    Ok(())
}

/// Claims `run`'s prompts with the device chain in `chain_file`, as the device route answered it.
pub(crate) async fn claim(
    client: &Client,
    server: &Url,
    token: &str,
    run: &str,
    chain_file: &std::path::Path,
) -> Result<(), String> {
    let text = std::fs::read_to_string(chain_file)
        .map_err(|error| format!("{}: {error}", chain_file.display()))?;
    let chain = DeviceChainDocument::from_text(text)
        .map_err(|_| format!("{} holds no JSON document", chain_file.display()))?;
    let url = path(
        server,
        &["v1", "user", "runs", run, "secret-prompts", "claim"],
    )?;
    let view: PromptsView = exchange_typed(
        client,
        token,
        Method::POST,
        url,
        None,
        Some(&ClaimRequest { chain }),
    )
    .await?;
    show(&view);
    Ok(())
}

/// Lets go of `run`'s prompts: the claimant's, or a person's with `access.manage`.
pub(crate) async fn release(
    client: &Client,
    server: &Url,
    token: &str,
    run: &str,
) -> Result<(), String> {
    let url = path(
        server,
        &["v1", "user", "runs", run, "secret-prompts", "release"],
    )?;
    let view: PromptsView =
        exchange_typed(client, token, Method::POST, url, None, None::<&()>).await?;
    show(&view);
    Ok(())
}
