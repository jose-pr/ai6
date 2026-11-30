//! `ai6ctl overlays` and `ai6ctl mcp`: the overlays and MCP servers loadouts issue, read through
//! the gateway's routes. The record lists are `/v1/user/roster/{overlays,mcps}`; what each
//! Station holds of the overlays is `/v1/user/overlays`; a server's tools are listed by
//! `POST /v1/user/mcp/{name}/tools`. What a server says of its tools is its author's text and is
//! printed with control characters replaced.

use clap::Subcommand;
use reqwest::{Client, Method, Url};
use serde_json::{Value, json};

use crate::access::{exchange, list, text, url};

#[derive(Debug, Subcommand)]
pub(crate) enum OverlaysCommand {
    /// List the overlay records, each with its pin and the Stations that hold it (needs
    /// config.read on config:overlay).
    List,
    /// Show one overlay record and what each Station holds of it: digest, skills, `bin/` and
    /// Python.
    Show {
        /// The overlay's name.
        name: String,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum McpCommand {
    /// List the MCP servers: name and command (needs config.read on config:mcp).
    List,
    /// Show one MCP server record.
    Show {
        /// The server's name.
        name: String,
    },
    /// Start the server on a Station, list its tools and stop it: names, descriptions and
    /// input schemas. Needs config.read on config:mcp; the request is audited.
    Tools {
        /// The server's name.
        name: String,
        /// Ask this Station; any Station that has the server takes it otherwise.
        #[arg(long)]
        station: Option<String>,
    },
}

/// One line per record of a roster listing: its key and `describe` of its definition.
fn record_lines(records: &Value, describe: impl Fn(&Value) -> String) -> Vec<String> {
    records["records"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|record| {
            format!(
                "{}\t{}",
                text(&record["key"]),
                describe(&record["definition"])
            )
        })
        .collect()
}

fn command_of(definition: &Value) -> String {
    definition["command"]
        .as_array()
        .map(|argv| argv.iter().map(text).collect::<Vec<_>>().join(" "))
        .unwrap_or_default()
}

/// What each Station holds of overlay `name`, one line each.
fn held_lines(held: &Value, name: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for station in held["stations"].as_array().into_iter().flatten() {
        for overlay in station["overlays"].as_array().into_iter().flatten() {
            if overlay["name"].as_str() == Some(name) {
                lines.push(format!(
                    "  held by {}\t{}\tskills: {}\tbin: {}\tpython: {}",
                    text(&station["station"]),
                    text(&overlay["digest"]),
                    list(&overlay["skills"]),
                    overlay["has_bin"].as_bool().unwrap_or(false),
                    overlay["has_python"].as_bool().unwrap_or(false),
                ));
            }
        }
    }
    lines
}

/// The tools of an answer, one block each, and the server's reason when it gave one.
pub(crate) fn tool_lines(answer: &Value) -> Vec<String> {
    let mut lines = Vec::new();
    let name = text(&answer["server"]);
    let station = text(&answer["station_id"]);
    match (
        answer["server_info"]["name"].as_str(),
        answer["server_info"]["version"].as_str(),
    ) {
        (Some(info), Some(version)) => lines.push(format!(
            "{name} on {station}: {} {}",
            crate::plain(info),
            crate::plain(version)
        )),
        (Some(info), None) => lines.push(format!("{name} on {station}: {}", crate::plain(info))),
        _ => lines.push(format!("{name} on {station}")),
    }
    for tool in answer["tools"].as_array().into_iter().flatten() {
        lines.push(format!("  {}", text(&tool["name"])));
        if let Some(description) = tool["description"].as_str() {
            for line in crate::plain_text(description).lines() {
                lines.push(format!("      {line}"));
            }
        }
        if !tool["input_schema"].is_null() {
            lines.push(format!(
                "      input: {}",
                crate::plain(&tool["input_schema"].to_string())
            ));
        }
    }
    if let Some(error) = answer["error"].as_str() {
        lines.push(format!("error: {}", crate::plain_text(error)));
    }
    lines
}

pub(crate) async fn overlays(
    client: &Client,
    server: &Url,
    token: &str,
    command: OverlaysCommand,
) -> Result<(), String> {
    let records = exchange(
        client,
        token,
        Method::GET,
        url(server, &["roster", "overlays"])?,
        None,
        None,
    )
    .await?;
    let held = exchange(
        client,
        token,
        Method::GET,
        url(server, &["overlays"])?,
        None,
        None,
    )
    .await?;
    match command {
        OverlaysCommand::List => {
            for record in records["records"].as_array().into_iter().flatten() {
                let name = text(&record["key"]);
                let pin = record["definition"]["pin"].as_str().unwrap_or("unpinned");
                println!("{name}\t{}", crate::plain(pin));
                for line in held_lines(&held, &name) {
                    println!("{line}");
                }
            }
        }
        OverlaysCommand::Show { name } => {
            let record = records["records"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|record| record["key"].as_str() == Some(&name))
                .ok_or_else(|| format!("there is no overlay {}", crate::plain(&name)))?;
            println!("{}", crate::plain(&name));
            if let Some(fields) = record["definition"].as_object() {
                for (field, value) in fields {
                    println!(
                        "  {}\t{}",
                        crate::plain(field),
                        crate::plain(&value.to_string())
                    );
                }
            }
            for line in held_lines(&held, &name) {
                println!("{line}");
            }
        }
    }
    Ok(())
}

pub(crate) async fn mcp(
    client: &Client,
    server: &Url,
    token: &str,
    command: McpCommand,
) -> Result<(), String> {
    match command {
        McpCommand::List => {
            let records = exchange(
                client,
                token,
                Method::GET,
                url(server, &["roster", "mcps"])?,
                None,
                None,
            )
            .await?;
            for line in record_lines(&records, command_of) {
                println!("{line}");
            }
        }
        McpCommand::Show { name } => {
            let records = exchange(
                client,
                token,
                Method::GET,
                url(server, &["roster", "mcps"])?,
                None,
                None,
            )
            .await?;
            let record = records["records"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|record| record["key"].as_str() == Some(&name))
                .ok_or_else(|| format!("there is no MCP server {}", crate::plain(&name)))?;
            println!("{}", crate::plain(&name));
            println!("  command\t{}", command_of(&record["definition"]));
            println!("  deny\t{}", list(&record["definition"]["deny"]));
        }
        McpCommand::Tools { name, station } => {
            let body = match station {
                Some(station) => json!({ "station_id": station }),
                None => json!({}),
            };
            let answer = exchange(
                client,
                token,
                Method::POST,
                url(server, &["mcp", &name, "tools"])?,
                None,
                Some(body),
            )
            .await?;
            for line in tool_lines(&answer) {
                println!("{line}");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_servers_words_are_shown_with_control_characters_replaced() {
        let lines = tool_lines(&json!({
            "server": "files",
            "station_id": "worker",
            "server_info": {"name": "files", "version": "2"},
            "tools": [{
                "name": "read",
                "description": "Reads\u{1b}[31m a file",
                "input_schema": {"type": "object"},
            }],
            "error": null,
        }));
        assert_eq!(lines[0], "files on worker: files 2");
        assert_eq!(lines[1], "  read");
        assert_eq!(lines[2], "      Reads\u{fffd}[31m a file");
        assert_eq!(lines[3], "      input: {\"type\":\"object\"}");
        assert_eq!(lines.len(), 4);
    }

    #[test]
    fn a_failing_servers_reason_ends_the_listing() {
        let lines = tool_lines(&json!({
            "server": "files",
            "station_id": "worker",
            "tools": [],
            "error": "refused: bad token",
        }));
        assert_eq!(lines, ["files on worker", "error: refused: bad token"]);
    }

    #[test]
    fn what_each_station_holds_of_an_overlay_is_one_line() {
        let held = json!({"stations": [
            {"station": "a", "overlays": [
                {"name": "tools", "digest": "sha256:1", "skills": ["x", "y"], "has_bin": true, "has_python": false},
                {"name": "other", "digest": "sha256:2", "skills": [], "has_bin": false, "has_python": false},
            ]},
            {"station": "b", "overlays": []},
        ]});
        assert_eq!(
            held_lines(&held, "tools"),
            ["  held by a\tsha256:1\tskills: x,y\tbin: true\tpython: false"]
        );
        assert!(held_lines(&held, "missing").is_empty());
    }

    #[test]
    fn a_servers_command_is_its_arguments_joined() {
        let records = json!({"records": [{"key": "files", "definition": {"command": ["mcp-files", "--root", "."]}}]});
        assert_eq!(
            record_lines(&records, command_of),
            ["files\tmcp-files --root ."]
        );
    }
}
