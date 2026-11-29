//! `ai6ctl ledger`: read the Run ledger the Station keeps for a Mission, through the gateway's
//! `/v1/user/operations/{operation}/missions/{mission}/ledger` route (needs `run.context` on the
//! Operation).

use std::path::PathBuf;

use clap::Subcommand;
use reqwest::{Client, Method, Url};

use crate::access::exchange;

#[derive(Debug, Subcommand)]
pub(crate) enum LedgerCommand {
    /// Print the ledger's current context: the latest compaction summary, then the lines after it
    /// (what a Run started from the ledger is given). `--full` prints every line.
    Context {
        /// The Mission's UID.
        mission_id: String,
        /// The Mission's Operation.
        #[arg(long)]
        operation: String,
        /// Every line the ledger holds, not only the current context.
        #[arg(long)]
        full: bool,
    },
    /// Write the ledger as a history file (`coqui-acp-history`), which other tools read.
    Export {
        /// The Mission's UID.
        mission_id: String,
        /// The Mission's Operation.
        #[arg(long)]
        operation: String,
        /// The file to write; it must not exist.
        #[arg(short = 'o', long)]
        out: PathBuf,
    },
}

fn address(server: &Url, operation: &str, mission: &str, view: &str) -> Result<Url, String> {
    let mut url = server.clone();
    url.path_segments_mut()
        .map_err(|_| "Universal Exports URL cannot contain path segments".to_owned())?
        .extend([
            "v1",
            "user",
            "operations",
            operation,
            "missions",
            mission,
            "ledger",
        ]);
    url.query_pairs_mut().append_pair("view", view);
    Ok(url)
}

pub(crate) async fn run(
    client: &Client,
    server: &Url,
    token: &str,
    command: LedgerCommand,
) -> Result<(), String> {
    match command {
        LedgerCommand::Context {
            mission_id,
            operation,
            full,
        } => {
            let view = if full { "full" } else { "context" };
            let ledger = exchange(
                client,
                token,
                Method::GET,
                address(server, &operation, &mission_id, view)?,
                None,
                None,
            )
            .await?;
            if let Some(summary) = ledger["summary"].as_str() {
                println!("summary\t{}", summary.escape_debug());
            }
            let content = ledger["content"].as_str().unwrap_or_default();
            print!("{content}");
            if !content.ends_with('\n') {
                println!();
            }
        }
        LedgerCommand::Export {
            mission_id,
            operation,
            out,
        } => {
            let ledger = exchange(
                client,
                token,
                Method::GET,
                address(server, &operation, &mission_id, "full")?,
                None,
                None,
            )
            .await?;
            let content = ledger["content"]
                .as_str()
                .ok_or("Universal Exports returned no ledger")?;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&out)
                .map_err(|error| format!("{}: {error}", out.display()))?;
            std::io::Write::write_all(&mut file, content.as_bytes())
                .map_err(|error| format!("{}: {error}", out.display()))?;
            println!("{}\t{} bytes", out.display(), content.len());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_route_names_the_mission_and_the_view() {
        let server = Url::parse("https://unex.example/").unwrap();
        let url = address(&server, "G", "0195-uid", "full").unwrap();
        assert_eq!(
            url.as_str(),
            "https://unex.example/v1/user/operations/G/missions/0195-uid/ledger?view=full"
        );
    }
}
